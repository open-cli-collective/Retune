//! Work that begins once a frontend can show results, and the way out.
use super::{
    spotify::{effective_sync_deadline, ConnectionState},
    AppEvent, Services,
};
use crate::{
    handover::Handover,
    local_files,
    message::{MessageCode, UserMessage},
    playback::{PlaybackBackend, PlaybackWorker},
    spotify_sync::scheduled_sync_deadline,
    store::{Cooldown, StoreError},
    unix_now,
};
use retune_spotify::{catalog::SpotifyCatalog, tokens::TokenStore};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

/// One phase for discretionary work. Each worker keeps its own timer so a
/// stalled provider never blocks persistence or wakes unrelated workers.
#[derive(Clone, Copy)]
pub(super) struct Cadence(tokio::time::Instant);

const STEP: Duration = Duration::from_secs(30);

impl Cadence {
    fn new() -> Self {
        Self(tokio::time::Instant::now())
    }

    fn deadline(self, earliest: tokio::time::Instant) -> tokio::time::Instant {
        let elapsed = earliest.duration_since(self.0);
        let lower =
            self.0 + Duration::from_secs(elapsed.as_secs() / STEP.as_secs() * STEP.as_secs());
        if lower < earliest {
            lower + STEP
        } else {
            lower
        }
    }

    pub(super) async fn after(self, delay: Duration) {
        tokio::time::sleep_until(self.deadline(tokio::time::Instant::now() + delay)).await;
    }
}

const CHECKPOINT_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const CHECKPOINT_POLL: Duration = Duration::from_secs(15 * 60);

// A slow refresh must not queue more ticks or block catalog maintenance.
async fn schedule_shadows<F: std::future::Future<Output = ()>>(
    cadence: Cadence,
    mut authorized: tokio::sync::watch::Receiver<bool>,
    mut check: impl FnMut() -> F,
) {
    while authorized.wait_for(|ready| *ready).await.is_ok() {
        check().await;
        tokio::select! {
            _ = cadence.after(Duration::from_secs(15 * 60)) => {},
            change = authorized.changed() => if change.is_err() { return },
        }
    }
}

#[derive(Default)]
pub(super) struct Maintenance {
    player: bool,
    closed: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Flush {
    Catalog,
    Daily,
    Exit,
}

/// Kept from `open` until `start`.
pub(super) struct Boot {
    pub(super) recovery_notice: Option<UserMessage>,
    pub(super) cooldown: Option<Cooldown>,
    pub(super) catalog_hydration: tokio::task::JoinHandle<Result<bool, StoreError>>,
    pub(super) playback_worker: PlaybackWorker,
    pub(super) handover: Option<Handover>,
}

/// How much a frontend wants running in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// Loads what is on disk. Contacts nobody until an action needs it, so a
    /// short-lived command never starts a sync the user did not ask for.
    OnDemand,
    /// Also connects, resumes unfinished work and keeps syncing.
    Full,
}

impl Services {
    /// Begins background work. Later calls do nothing.
    pub fn start(self: &Arc<Self>, background: Background) {
        let Some(boot) = self.boot.lock().expect("boot mutex poisoned").take() else {
            return;
        };
        if let Some(notice) = boot.recovery_notice {
            let _ = self.emit(AppEvent::Notice(notice));
        }
        let handed_over = boot.handover.is_some();
        if background == Background::Full {
            self.maintenance
                .lock()
                .expect("maintenance mutex poisoned")
                .player = true;
            let session = boot.handover.and_then(|handover| handover.session);
            if let Some(Err(error)) = session.map(|left| self.playback.expect_session(left)) {
                let cause = error.into();
                self.notify_error(MessageCode::PlaybackNotResumed { cause });
            }
        }
        let cadence = Cadence::new();
        let mut tasks = vec![
            crate::tasks::spawn(Arc::clone(self).keep_catalog(
                boot.catalog_hydration,
                background,
                cadence,
            )),
            crate::tasks::spawn(Arc::clone(self).start_lastfm(background, cadence)),
            self.start_playback(boot.playback_worker),
        ];
        if background == Background::Full {
            let player = Arc::clone(self);
            tasks.push(crate::tasks::spawn(schedule_shadows(
                cadence,
                self.shadow_authorized.subscribe(),
                move || {
                    let player = Arc::clone(&player);
                    async move {
                        let now = unix_now();
                        if player.playlists.read_snapshot().is_ok_and(|cache| {
                            cache
                                .playlists
                                .iter()
                                .any(|p| p.shadow.as_ref().is_some_and(|s| s.due(now)))
                        }) {
                            // The lifecycle checks account and freshness again under the gate.
                            let _ = player.refresh_shadows(None, false, |_| {}).await;
                        }
                    }
                },
            )));
            crate::tasks::spawn(Arc::clone(self).backfill_local_metadata());
            tasks.push(crate::tasks::spawn(
                Arc::clone(self).start_spotify(boot.cooldown, handed_over),
            ));
        }
        self.background
            .lock()
            .expect("background tasks mutex poisoned")
            .extend(tasks.iter().map(|task| task.abort_handle()));
    }

    /// Waits until the Spotify catalog and Last.fm state have been read, or
    /// reported unreadable. Windows can show their loading state instead.
    pub async fn ready(&self) {
        let _ = self.hydrated.subscribe().wait_for(|done| *done == 2).await;
    }

    fn hydration_done(&self) {
        self.hydrated.send_modify(|done| *done += 1);
    }

    fn periodic_flush(
        &self,
        background: Background,
        now: tokio::time::Instant,
        next_check: &mut tokio::time::Instant,
    ) -> Option<Flush> {
        if background == Background::Full && now >= *next_check {
            *next_check = now + CHECKPOINT_POLL;
            return Some(Flush::Daily);
        }
        // This is a hint only. Contention goes through the normal worker,
        // which rechecks under the flush gate before touching the disk.
        let clean = self.spotify_catalog.try_lock().is_ok_and(|catalog| {
            catalog.generation()
                == self
                    .spotify_catalog_saved_generation
                    .load(Ordering::Acquire)
        });
        (!clean).then_some(Flush::Catalog)
    }

    async fn keep_catalog(
        self: Arc<Self>,
        hydration: tokio::task::JoinHandle<Result<bool, StoreError>>,
        background: Background,
        cadence: Cadence,
    ) {
        match hydration.await {
            Ok(Ok(true)) => {
                let _ = self.emit(AppEvent::LibraryChanged);
            }
            Ok(Ok(false)) => {
                log::debug!("Skipped stale Spotify catalog hydration");
            }
            Ok(Err(error)) => {
                let text = format!("Could not load the Spotify catalog: {error}");
                self.notify_error(MessageCode::SpotifyLibraryNotLoaded.saying(text))
            }
            Err(error) => {
                let text = format!("Spotify catalog hydration failed: {error}");
                self.notify_error(MessageCode::SpotifyLibraryNotLoaded.saying(text))
            }
        }
        self.hydration_done();
        let mut interval = tokio::time::interval_at(
            cadence.deadline(tokio::time::Instant::now().max(cadence.0 + STEP)),
            STEP,
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Reuse the catalog worker and its wakeups. The first check is after
        // startup, so a long-closed player can catch up without slowing launch.
        let mut next_check = tokio::time::Instant::now();
        loop {
            interval.tick().await;
            let Some(flush) =
                self.periodic_flush(background, tokio::time::Instant::now(), &mut next_check)
            else {
                continue;
            };
            match self.spawn_flush(flush).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    log::warn!("Could not persist Spotify catalog: {error}");
                }
                Err(error) => {
                    log::warn!("Spotify catalog persistence task failed: {error}");
                }
            }
        }
    }

    async fn backfill_local_metadata(self: Arc<Self>) {
        let services = Arc::clone(&self);
        match crate::tasks::spawn_blocking(move || {
            // Avoid cloning the entire library just to discover there is no work.
            if !local_files::needs_backfill(&services.library.read_snapshot()) {
                return Ok(false);
            }
            services
                .library
                .mutate(|library| Ok(local_files::backfill_metadata(library)))
        })
        .await
        {
            Ok(Ok(true)) => {
                let _ = self.emit(AppEvent::LibraryChanged);
            }
            Ok(Ok(false)) => {}
            Ok(Err(error)) => self.notify_error(error),
            Err(error) => self.notify_error(error.to_string()),
        }
    }

    async fn start_lastfm(self: Arc<Self>, background: Background, cadence: Cadence) {
        let enabled = self.settings.shared().lastfm_scrobbling;
        let (lastfm_result, import_result) =
            tokio::join!(self.lastfm.hydrate(), self.lastfm_import.hydrate());
        if import_result.is_ok() {
            let _ = self.emit(AppEvent::ImportChanged);
        }
        if let Err(error) = &lastfm_result {
            self.notify_error(error.clone());
        }
        if let Err(error) = &import_result {
            self.notify_error(error.clone());
        }
        self.hydration_done();
        if background == Background::OnDemand {
            return;
        }
        // Sends what is waiting.
        self.lastfm.set_enabled(enabled).await;
        let _ = self.set_lastfm_scrobbling(enabled).await;
        if import_result.is_ok() {
            self.resume_import().await;
            self.resume_apply().await;
            let _ = self.lastfm_import.backfill_completed_mappings().await;
            if lastfm_result.is_ok() && self.lastfm.state().await.connected {
                let _ = self.sync_plays().await;
            }
            if lastfm_result.is_ok() {
                self.poll_plays(cadence).await;
            }
        }
    }

    /// Sets aside a token file that cannot be decrypted, so the user can
    /// connect again.
    fn load_credentials(&self) -> Result<(ConnectionState, Option<UserMessage>), UserMessage> {
        match self.token_store.load() {
            Ok(tokens) => Ok((ConnectionState::from_tokens(tokens), None)),
            Err(retune_spotify::Error::TokenStoreCorrupt(error)) => {
                let corrupt = quarantine_token_file(
                    &self.app_data_dir,
                    self.development_credentials,
                    unix_now(),
                )
                .map_err(|error| {
                    MessageCode::SpotifyTokensInaccessible.saying(error.to_string())
                })?;
                let moved_to = corrupt.display().to_string();
                Ok((
                    ConnectionState::from_tokens(None),
                    Some(MessageCode::SpotifySignInDamaged { moved_to: moved_to.clone() }.saying(format!(
                        "Retune could not load your Spotify credentials ({error}). The damaged file was moved to {moved_to}. Reconnect Spotify to continue."
                    ))),
                ))
            }
            Err(error) => {
                log::warn!("Token store unavailable at startup: {error}");
                Ok((ConnectionState::from_tokens(None), None))
            }
        }
    }

    async fn start_spotify(self: Arc<Self>, cooldown: Option<Cooldown>, handed_over: bool) {
        let settings = self.settings.shared();
        let services = Arc::clone(&self);
        let loaded = crate::tasks::spawn_blocking(move || services.load_credentials())
            .await
            .map_err(|error| error.to_string().into())
            .and_then(|loaded| loaded);
        let (connection, notice) = loaded.unwrap_or_else(|error| {
            self.notify_error(error);
            (ConnectionState::from_tokens(None), None)
        });
        if let Some(notice) = notice {
            log::warn!("{notice}");
            let _ = self.emit(AppEvent::Notice(notice));
        }
        if let Err(error) = self.publish_connection().await {
            self.notify_error(error);
        }
        let action = startup_action(
            &connection,
            &settings.spotify_client_id,
            settings.auto_connect,
            settings.last_full_sync,
            settings.next_spotify_sync,
            cooldown,
            unix_now(),
        );
        if action == StartupAction::Nothing && connection.connected {
            if let Some(deadline) = effective_sync_deadline(
                scheduled_sync_deadline(settings.next_spotify_sync, settings.last_full_sync),
                cooldown,
                unix_now(),
            ) {
                self.schedule_auto_resume(deadline);
            }
        }
        if connection.connected
            && connection.playback_authorized
            && settings.playback_backend == PlaybackBackend::Local
        {
            if let Err(error) = self.switch_to_local(settings.volume).await {
                self.notify_error(error);
            }
        }
        // Last.fm ignores what plays before it has read its state.
        self.ready().await;
        self.take_over().await;
        let result = match action {
            StartupAction::Sync => self.sync_spotify().await,
            StartupAction::Connect => self.connect_spotify().await,
            // The last program read the playlists. Asking Spotify again at
            // every switch would use up what it allows.
            StartupAction::Nothing if handed_over => Ok(()),
            StartupAction::Nothing => match self.provider() {
                Ok(client) => self.sync_playlists(client.as_ref()).await,
                Err(error) => Err(error),
            },
        };
        if let Err(error) = result {
            log::warn!("Spotify startup work failed (sync action {action:?}): {error}");
            let _ = self.emit(AppEvent::SyncStatusChanged);
            if let Some(event) = startup_failure_event(action, error) {
                let _ = self.emit(event);
            }
        }
    }

    async fn switch_to_local(&self, volume: u8) -> Result<(), UserMessage> {
        let client = self.provider()?;
        client.load_tokens().await?.ok_or_else(|| {
            MessageCode::SpotifyNotConnected
                .saying("Connect to Spotify before enabling built-in playback.")
        })?;
        self.playback.switch_to_local(client.as_ref(), volume).await
    }

    /// Saves what is still in memory and stops the background work. Call once
    /// before the process exits, or before opening the same folder again.
    pub async fn shutdown(self: &Arc<Self>) {
        self.sync_orchestrator.close();
        match tokio::time::timeout(Duration::from_secs(3), self.playback_effects.shutdown()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("{error}"),
            Err(_) => log::warn!("Timed out draining playback persistence at exit"),
        }
        let tasks = std::mem::take(
            &mut *self
                .background
                .lock()
                .expect("background tasks mutex poisoned"),
        );
        for task in tasks {
            task.abort();
        }
        self.importer_window.shutdown().await;
        self.lastfm.shutdown().await;
        match self.spawn_flush(Flush::Exit).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Could not persist Spotify catalog at exit: {error}"),
            Err(error) => log::warn!("Spotify catalog exit task failed: {error}"),
        }
    }

    fn spawn_flush(self: &Arc<Self>, flush: Flush) -> tokio::task::JoinHandle<Result<(), String>> {
        // Aborting the timer cannot cancel a queued or running blocking job.
        // Exit drains a running job and bars late jobs from taking the folder.
        let gate = Arc::clone(&self.maintenance);
        let services = Arc::downgrade(self);
        crate::tasks::spawn_blocking(move || {
            let mut maintenance = gate.lock().expect("maintenance mutex poisoned");
            if maintenance.closed {
                return Ok(());
            }
            let Some(services) = services.upgrade() else {
                return Ok(());
            };
            maintenance.closed = matches!(flush, Flush::Exit);
            let result = services.flush_spotify_catalog();
            if maintenance.player {
                match flush {
                    Flush::Catalog => {}
                    Flush::Daily => services.maintain_checkpoint(CHECKPOINT_AGE),
                    Flush::Exit => services.maintain_checkpoint(Duration::ZERO),
                }
            }
            result
        })
    }

    fn maintain_checkpoint(&self, minimum_age: Duration) {
        if self.sync_orchestrator.running()
            || self.local_import_active.load(Ordering::Acquire)
            || self.lastfm_import.is_working()
            || self.lastfm_import.work.busy()
        {
            return;
        }
        if let Err(error) = self.library.checkpoint_if_idle(minimum_age) {
            log::warn!("Could not consolidate library edits: {error}");
        }
    }

    fn flush_spotify_catalog(&self) -> Result<(), String> {
        let _flush = self
            .spotify_catalog_flush_gate
            .lock()
            .expect("Spotify catalog flush gate poisoned");
        let (catalog, generation) = {
            let catalog = self
                .spotify_catalog
                .lock()
                .expect("Spotify catalog mutex poisoned");
            if catalog.generation()
                == self
                    .spotify_catalog_saved_generation
                    .load(Ordering::Acquire)
            {
                return Ok(());
            }
            (catalog.clone(), catalog.generation())
        };
        self.spotify_catalog_store
            .save(&catalog)
            .map_err(|error| error.to_string())?;
        let current_generation = self
            .spotify_catalog
            .lock()
            .expect("Spotify catalog mutex poisoned")
            .generation();
        if current_generation == generation {
            self.spotify_catalog_saved_generation
                .store(generation, Ordering::Release);
        }
        Ok(())
    }
}

fn quarantine_token_file(
    app_data_dir: &std::path::Path,
    use_dev_token_store: bool,
    timestamp: u64,
) -> std::io::Result<PathBuf> {
    let name = if use_dev_token_store {
        "dev-tokens.json"
    } else {
        "tokens.enc"
    };
    let path = app_data_dir.join(name);
    let quarantined = app_data_dir.join(format!("{name}.corrupt-{timestamp}"));
    fs::rename(path, &quarantined)?;
    Ok(quarantined)
}

pub(super) fn spawn_catalog_hydration<E: Send + 'static>(
    catalog: Arc<Mutex<SpotifyCatalog>>,
    saved_generation: Arc<AtomicU64>,
    flush_gate: Arc<Mutex<()>>,
    load: impl FnOnce() -> Result<SpotifyCatalog, E> + Send + 'static,
) -> tokio::task::JoinHandle<Result<bool, E>> {
    let baseline = catalog
        .lock()
        .expect("Spotify catalog mutex poisoned")
        .generation();
    crate::tasks::spawn_blocking(move || {
        let loaded = load()?;
        let _flush = flush_gate
            .lock()
            .expect("Spotify catalog flush gate poisoned");
        let mut current = catalog.lock().expect("Spotify catalog mutex poisoned");
        if current.generation() != baseline {
            return Ok(false);
        }
        let generation = loaded.generation();
        *current = loaded;
        saved_generation.store(generation, Ordering::Release);
        Ok(true)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupAction {
    Sync,
    Connect,
    Nothing,
}

fn startup_action(
    connection: &ConnectionState,
    client_id: &str,
    auto_connect: bool,
    last_full_sync: Option<u64>,
    next_spotify_sync: Option<u64>,
    cooldown: Option<Cooldown>,
    now: u64,
) -> StartupAction {
    if connection.connected {
        let next_sync = scheduled_sync_deadline(next_spotify_sync, last_full_sync);
        match effective_sync_deadline(next_sync, cooldown, now) {
            Some(deadline) if deadline > now => StartupAction::Nothing,
            _ => StartupAction::Sync,
        }
    } else if auto_connect && !client_id.trim().is_empty() {
        StartupAction::Connect
    } else {
        StartupAction::Nothing
    }
}

/// `Nothing` still refreshes playlists in the background. Nobody asked for that
/// and the cached playlists stay in place, so its failure is only logged.
fn startup_failure_event(action: StartupAction, error: UserMessage) -> Option<AppEvent> {
    match action {
        StartupAction::Sync => Some(AppEvent::SyncFailed),
        StartupAction::Connect => Some(AppEvent::OperationError(error)),
        StartupAction::Nothing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lastfm::{connection, importer},
        store::{CooldownKind, FsSpotifyCatalogStore, SpotifyLibraryState},
    };
    use retune_core::model::Library;
    use retune_spotify::client::Track as SpotifyTrack;

    #[test]
    fn staggered_workers_share_deadlines_without_shortening_backoff() {
        use std::collections::BTreeSet;
        let grid = Cadence::new();
        let mut original = BTreeSet::new();
        let mut aligned = BTreeSet::new();
        for (offset, period) in [(1, 30), (2, 300), (3, 900)] {
            for n in 1..=3600 / period {
                let earliest =
                    grid.0 + Duration::from_secs(n * period) + Duration::from_millis(offset);
                let due = grid.deadline(earliest);
                assert!(due >= earliest && due - earliest < STEP);
                assert_eq!(grid.deadline(due), due);
                original.insert(earliest);
                aligned.insert(due);
            }
        }
        assert_eq!((original.len(), aligned.len()), (136, 120));
    }

    #[tokio::test(start_paused = true)]
    async fn shadow_checks_park_until_authorized_and_resume_immediately() {
        let (ready, rx) = tokio::sync::watch::channel(false);
        let (tx, mut checks) = tokio::sync::mpsc::unbounded_channel();
        let worker = tokio::spawn(schedule_shadows(Cadence::new(), rx, move || {
            tx.send(()).unwrap();
            std::future::ready(())
        }));
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(3600)).await;
        tokio::task::yield_now().await;
        assert!(checks.is_empty());
        ready.send(true).unwrap();
        tokio::task::yield_now().await;
        checks.try_recv().unwrap();
        for _ in 0..4 {
            tokio::time::advance(Duration::from_secs(899)).await;
            tokio::task::yield_now().await;
            assert!(checks.is_empty());
            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
            checks.try_recv().unwrap();
        }
        ready.send(false).unwrap();
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(3600)).await;
        tokio::task::yield_now().await;
        assert!(checks.is_empty());
        ready.send(true).unwrap();
        tokio::task::yield_now().await;
        checks.try_recv().unwrap();
        drop(ready);
        worker.await.unwrap();
    }

    #[test]
    fn catalog_hydration_starts_without_a_current_tokio_runtime() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let hydration = spawn_catalog_hydration(
            Arc::new(Mutex::new(SpotifyCatalog::default())),
            Arc::new(AtomicU64::new(0)),
            Arc::new(Mutex::new(())),
            || Ok::<_, std::io::Error>(SpotifyCatalog::default()),
        );

        assert!(crate::tasks::block_on(hydration).unwrap().unwrap());
    }

    #[tokio::test]
    async fn catalog_hydration_is_non_blocking_stale_safe_and_reports_load_failure() {
        fn catalog(uri: &str) -> SpotifyCatalog {
            let mut catalog = SpotifyCatalog::default();
            catalog.observe_track(&SpotifyTrack {
                uri: uri.into(),
                name: uri.into(),
                duration_ms: Some(1_000),
                track_number: Some(1),
                disc_number: Some(1),
                artists: vec![],
                album: None,
            });
            catalog
        }

        let current = Arc::new(Mutex::new(SpotifyCatalog::default()));
        let saved = Arc::new(AtomicU64::new(0));
        let gate = Arc::new(Mutex::new(()));
        let (entered, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let hydration = spawn_catalog_hydration(
            Arc::clone(&current),
            Arc::clone(&saved),
            Arc::clone(&gate),
            move || {
                entered.send(()).unwrap();
                released.recv().unwrap();
                Ok::<_, std::io::Error>(catalog("spotify:track:loaded"))
            },
        );
        started.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(current.lock().unwrap().counts().tracks, 0);
        release.send(()).unwrap();
        assert!(hydration.await.unwrap().unwrap());
        assert!(current
            .lock()
            .unwrap()
            .complete_track("spotify:track:loaded")
            .is_some());
        assert_eq!(
            saved.load(Ordering::Acquire),
            current.lock().unwrap().generation()
        );

        let (entered, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let hydration = spawn_catalog_hydration(
            Arc::clone(&current),
            Arc::clone(&saved),
            Arc::clone(&gate),
            move || {
                entered.send(()).unwrap();
                released.recv().unwrap();
                Ok::<_, std::io::Error>(catalog("spotify:track:stale"))
            },
        );
        started.recv_timeout(Duration::from_secs(1)).unwrap();
        current.lock().unwrap().observe_track(&SpotifyTrack {
            uri: "spotify:track:current".into(),
            name: "Current".into(),
            duration_ms: Some(1_000),
            track_number: Some(1),
            disc_number: Some(1),
            artists: vec![],
            album: None,
        });
        release.send(()).unwrap();
        assert!(!hydration.await.unwrap().unwrap());
        {
            let snapshot = current.lock().unwrap();
            assert!(snapshot.complete_track("spotify:track:current").is_some());
            assert!(snapshot.complete_track("spotify:track:stale").is_none());
        }

        let failed =
            spawn_catalog_hydration(Arc::clone(&current), Arc::clone(&saved), gate, || {
                Err::<SpotifyCatalog, _>(std::io::Error::other("broken"))
            })
            .await
            .unwrap();
        assert_eq!(failed.unwrap_err().to_string(), "broken");
        assert!(current
            .lock()
            .unwrap()
            .complete_track("spotify:track:current")
            .is_some());
    }

    #[test]
    fn corrupt_token_quarantine_preserves_the_damaged_file() {
        for (use_dev_store, name) in [(true, "dev-tokens.json"), (false, "tokens.enc")] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join(name);
            fs::write(&path, b"damaged").unwrap();

            let quarantined = quarantine_token_file(directory.path(), use_dev_store, 42).unwrap();

            assert!(!path.exists());
            assert_eq!(
                quarantined.file_name().unwrap().to_string_lossy(),
                format!("{name}.corrupt-42")
            );
            assert_eq!(fs::read(quarantined).unwrap(), b"damaged");
        }
    }

    #[test]
    fn startup_playlist_refresh_failure_is_not_shown() {
        let quota = || UserMessage::from("Spotify Development Mode quota exhausted for /me");
        assert!(startup_failure_event(StartupAction::Nothing, quota()).is_none());
        assert!(matches!(
            startup_failure_event(StartupAction::Sync, quota()),
            Some(AppEvent::SyncFailed)
        ));
        assert!(matches!(
            startup_failure_event(StartupAction::Connect, quota()),
            Some(AppEvent::OperationError(error)) if error == quota()
        ));
    }

    #[test]
    fn startup_action_syncs_connects_or_does_nothing() {
        let connected = ConnectionState {
            session_revision: 0,
            connected: true,
            needs_reauth: false,
            playback_authorized: false,
            missing_scopes: vec![],
        };
        let disconnected = ConnectionState::from_tokens(None);
        let needs_reauth = ConnectionState {
            session_revision: 0,
            connected: true,
            needs_reauth: true,
            playback_authorized: false,
            missing_scopes: vec!["playlist-read-private".into()],
        };
        assert_eq!(
            startup_action(&connected, "", false, None, None, None, 1_000),
            StartupAction::Sync
        );
        assert_eq!(
            startup_action(&connected, "", false, Some(999), None, None, 1_000),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(&connected, "", false, Some(99), None, None, 1_000),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(&connected, "", false, None, Some(999), None, 1_000),
            StartupAction::Sync
        );
        assert_eq!(
            startup_action(&connected, "", false, None, Some(1_001), None, 1_000,),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(
                &connected,
                "",
                false,
                None,
                Some(999),
                Some(Cooldown {
                    kind: CooldownKind::Quota,
                    deadline: 1_200,
                }),
                1_000,
            ),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(&disconnected, "client-id", true, None, None, None, 1_000),
            StartupAction::Connect
        );
        assert_eq!(
            startup_action(&disconnected, "", true, None, None, None, 1_000),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(&disconnected, "client-id", false, None, None, None, 1_000),
            StartupAction::Nothing
        );
        assert_eq!(
            startup_action(&needs_reauth, "client-id", true, None, None, None, 1_000),
            StartupAction::Sync
        );
        assert_eq!(
            scheduled_sync_deadline(None, Some(1_000)),
            Some(1_000 + 24 * 60 * 60)
        );
    }

    async fn open_player(directory: &tempfile::TempDir, mode: Background) -> Arc<Services> {
        // Do not race the unrelated metadata backfill that saves a new
        // checkpoint on the first full startup with a demo library.
        use crate::store::{FsOverlayStore, OverlayStore};
        let mut library = crate::fixture::library();
        local_files::backfill_metadata(&mut library);
        assert!(!local_files::needs_backfill(&library));
        FsOverlayStore::new(directory.path())
            .save(&library)
            .unwrap();
        let files = crate::startup::load(directory.path(), Default::default()).unwrap();
        let host = crate::services::Host {
            version: "test".into(),
            development_credentials: true,
            lastfm: None,
            events: Arc::new(|_| Ok(())),
            open_url: Arc::new(|_| Ok(())),
        };
        let services = Services::open(files, host).unwrap();
        services.start(mode);
        services.ready().await;
        services
    }

    #[tokio::test]
    async fn exit_drains_maintenance_while_transactions_can_start_but_not_write() {
        let directory = tempfile::tempdir().unwrap();
        let services = open_player(&directory, Background::Full).await;
        let uri = services.library.read_snapshot().tracks()[0].uri.clone();
        services.library.record_play(&uri, 10).unwrap();
        let path = directory.path().join("library.json");
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(86400))
            .unwrap();
        let hook = crate::store::SaveHook::new(false);
        services
            .library
            .store_for_test()
            .arm_save(Arc::clone(&hook));
        let periodic = services.spawn_flush(Flush::Daily);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !hook.is_reached() {
                assert!(!periodic.is_finished());
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        hook.wait_until_reached();
        // Queue a normal edit first. Even a no-op must wait for the writer
        // before checking the track, without monopolizing transaction admission.
        let editor = services.library.clone();
        let edit = tokio::task::spawn_blocking(move || {
            let snapshot = editor.read_snapshot();
            let track = &snapshot.tracks()[0];
            editor.set_track_enabled(track.id, track.enabled).unwrap();
        });
        let queued =
            tokio::time::timeout(Duration::from_secs(2), services.library.edit_waiting()).await;
        let (send, admitted) = tokio::sync::oneshot::channel();
        let writer = services.library.clone();
        let commit = tokio::task::spawn_blocking(move || {
            let _transaction = writer.begin_transaction().unwrap();
            let _ = send.send(());
            let _gate = writer.commit_gate().unwrap();
        });
        let responsive = tokio::time::timeout(Duration::from_secs(2), admitted).await;
        let player = Arc::clone(&services);
        let mut exit = tokio::spawn(async move { player.shutdown().await });
        let waiting = tokio::time::timeout(Duration::from_millis(200), &mut exit)
            .await
            .is_err();
        let write_blocked = !commit.is_finished() && !edit.is_finished();
        hook.release();
        queued.unwrap();
        responsive.unwrap().unwrap();
        assert!(waiting && write_blocked);
        commit.await.unwrap();
        edit.await.unwrap();
        periodic.await.unwrap().unwrap();
        exit.await.unwrap();
        assert!(services.maintenance.lock().unwrap().closed);
        assert_eq!(
            retune_core::io::import(&fs::read(path).unwrap()).unwrap(),
            services.library.snapshot()
        );
    }

    #[tokio::test]
    async fn only_players_consolidate_dirty_state_at_exit_and_defer_while_busy() {
        for mode in [Background::Full, Background::OnDemand] {
            let directory = tempfile::tempdir().unwrap();
            let services = open_player(&directory, mode).await;
            let path = directory.path().join("library.json");
            let before = fs::read(&path).unwrap();
            let uri = services.library.read_snapshot().tracks()[0].uri.clone();
            assert!(services.library.record_play(&uri, 10).unwrap());
            let worker = services.lastfm_import.work.lease();
            services.maintain_checkpoint(Duration::ZERO);
            drop(worker);
            assert_eq!(fs::read(&path).unwrap(), before);
            let sync = services.sync_orchestrator.begin().unwrap();
            services.maintain_checkpoint(Duration::ZERO);
            drop(sync);
            assert_eq!(fs::read(&path).unwrap(), before);
            services.shutdown().await;
            let after = fs::read(path).unwrap();
            if mode == Background::Full {
                assert_ne!(after, before);
                assert_eq!(
                    retune_core::io::import(&after).unwrap(),
                    services.library.snapshot()
                );
            } else {
                assert_eq!(after, before);
            }
        }
    }

    #[tokio::test]
    async fn nothing_keeps_the_services_or_their_folder_after_shutdown() {
        let directory = tempfile::tempdir().unwrap();
        let open = || crate::startup::load(directory.path(), Default::default());
        let mut files = open().unwrap();
        for _ in 0..2 {
            let host = crate::services::Host {
                version: "test".into(),
                development_credentials: true,
                lastfm: None,
                events: Arc::new(|_| Ok(())),
                open_url: Arc::new(|_| Ok(())),
            };
            let services = Services::open(files, host).unwrap();
            services.start(Background::Full);
            services.ready().await;
            services.shutdown().await;

            let left = Arc::downgrade(&services);
            drop(services);
            files = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    // The folder is free only after the last holder is gone.
                    match (left.strong_count(), open()) {
                        (0, Ok(files)) => return files,
                        _ => tokio::time::sleep(Duration::from_millis(5)).await,
                    }
                }
            })
            .await
            .expect("a task still holds the services, or their folder");
        }
    }

    #[tokio::test]
    async fn an_import_is_not_finished_while_one_apply_worker_hands_over() {
        let directory = tempfile::tempdir().unwrap();
        let services = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        );
        let worker = services.lastfm_import.work.lease();
        let finished = services.import_finished();
        tokio::pin!(finished);
        tokio::time::timeout(Duration::from_millis(400), &mut finished)
            .await
            .expect_err("a worker is left");
        drop(worker);
        tokio::time::timeout(Duration::from_secs(5), finished)
            .await
            .expect("nothing is left");
    }

    #[tokio::test]
    async fn only_a_full_start_sends_waiting_scrobbles() {
        let directory = tempfile::tempdir().unwrap();
        let write = |name: &str, value: serde_json::Value| {
            std::fs::write(directory.path().join(name), value.to_string()).unwrap();
        };
        write(
            "dev-lastfm-session.json",
            serde_json::json!({ "username": "user", "key": "session" }),
        );
        write(
            "lastfm-scrobbles.json",
            serde_json::json!({ "version": 2, "owner": "user", "pending": [{
                "artist": "Artist", "track": "Song", "album": null,
                "durationSecs": 180, "timestamp": 1, "owner": "user",
            }] }),
        );
        let (lastfm, network) =
            connection::Service::new_with_fake_executor(directory.path(), true, true);
        let services = Arc::new(Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            Arc::clone(&lastfm),
            importer::Service::new(directory.path()),
        ));
        services
            .settings
            .mutate(
                |settings| {
                    settings.lastfm_scrobbling = true;
                    Ok(())
                },
                |_, _| Ok(()),
            )
            .await
            .unwrap();

        Arc::clone(&services)
            .start_lastfm(Background::OnDemand, Cadence::new())
            .await;
        assert!(lastfm.state().await.connected);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(network.requests().is_empty());

        network.queue_network_failure();
        let full = tokio::spawn(services.start_lastfm(Background::Full, Cadence::new()));
        tokio::time::timeout(Duration::from_secs(5), async {
            while network.requests().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a full start sends them");
        full.abort();
    }

    #[test]
    fn spotify_catalog_flush_persists_dirty_data_and_clear() {
        let directory = tempfile::tempdir().unwrap();
        let state = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        );
        state
            .spotify_catalog
            .lock()
            .unwrap()
            .observe_track(&SpotifyTrack {
                uri: "spotify:track:one".into(),
                name: "One".into(),
                duration_ms: Some(1_000),
                track_number: Some(1),
                disc_number: Some(1),
                artists: vec![],
                album: None,
            });

        state.flush_spotify_catalog().unwrap();
        let store = FsSpotifyCatalogStore::new(directory.path());
        assert_eq!(store.load().unwrap().counts().tracks, 1);

        state.spotify_catalog.lock().unwrap().clear();
        state.flush_spotify_catalog().unwrap();
        assert_eq!(store.load().unwrap().counts().tracks, 0);
    }

    #[test]
    fn concurrent_catalog_flushes_leave_a_parseable_current_generation() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        ));
        state
            .spotify_catalog
            .lock()
            .unwrap()
            .observe_track(&SpotifyTrack {
                uri: "spotify:track:current".into(),
                name: "Current".into(),
                duration_ms: Some(1_000),
                track_number: Some(1),
                disc_number: Some(1),
                artists: vec![],
                album: None,
            });
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let state = Arc::clone(&state);
                scope.spawn(move || state.flush_spotify_catalog().unwrap());
            }
        });

        let persisted = FsSpotifyCatalogStore::new(directory.path()).load().unwrap();
        assert_eq!(persisted.counts().tracks, 1);
        assert_eq!(
            state
                .spotify_catalog_saved_generation
                .load(Ordering::Acquire),
            state.spotify_catalog.lock().unwrap().generation()
        );
    }

    #[test]
    fn quiet_catalog_dispatches_only_player_checkpoint_work() {
        let directory = tempfile::tempdir().unwrap();
        let services = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        );
        let start = tokio::time::Instant::now();
        for mode in [Background::Full, Background::OnDemand] {
            let mut next = start;
            let jobs: Vec<_> = (1..=120)
                .filter_map(|n| {
                    services.periodic_flush(mode, start + Duration::from_secs(n * 30), &mut next)
                })
                .collect();
            if mode == Background::Full {
                assert_eq!(
                    jobs,
                    [Flush::Daily, Flush::Daily, Flush::Daily, Flush::Daily]
                );
            } else {
                assert!(jobs.is_empty());
            }
        }
        let mut next = start + CHECKPOINT_POLL;
        let mut catalog = services.spotify_catalog.lock().unwrap();
        assert_eq!(
            services.periodic_flush(Background::Full, start, &mut next),
            Some(Flush::Catalog)
        );
        catalog.bind_searches_to_account("fixture");
        drop(catalog);
        assert_eq!(
            services.periodic_flush(Background::OnDemand, start, &mut next),
            Some(Flush::Catalog)
        );
        assert_eq!(
            services.periodic_flush(Background::Full, start + CHECKPOINT_POLL, &mut next),
            Some(Flush::Daily)
        );
    }

    #[test]
    fn clean_spotify_catalog_flush_does_not_write() {
        let directory = tempfile::tempdir().unwrap();
        let state = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        );

        state.flush_spotify_catalog().unwrap();

        assert!(!directory.path().join("spotify-catalog.json").exists());
    }

    #[test]
    fn listener_starts_without_a_current_tokio_runtime() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let playback = Arc::new(crate::playback::Playback::default());
        let listener = crate::tasks::spawn(playback.listen(|| Err("offline".into()), |_| {}));

        listener.abort();
    }
}
