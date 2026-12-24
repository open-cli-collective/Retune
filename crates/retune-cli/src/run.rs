//! Runs one command against the services.
use crate::{
    args::{
        Backup, Command, Edit, Filter, Import, Lastfm, Merge, Play, Playlist, Settings, Sort,
        Spotify,
    },
    events::Player,
};
use retune_app::{
    artwork::Cover,
    lastfm::importer::ImportMatchSelection,
    library_view::{BrowseTracks, Projection, TrackView},
    playback::{PlayOutcome, PlayRequest, QueueRequest, TransportPreference},
    playback_resources::{PlaybackResource, PlaylistQueue},
    playlist_view::{PlaylistRow, PlaylistTracksReply},
    services::{ListSource, Services},
    settings::SettingsView,
    shadow_playlists::Progress,
    track_edits::{GetInfoEdit, GetInfoTargets, RatingChange},
    track_order::TrackSort,
    BrowseRequest,
};
use retune_core::model::TrackId;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::{
    io::{IsTerminal, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

pub struct Session {
    pub services: Arc<Services>,
    pub player: Arc<watch::Sender<Player>>,
}

/// Spotify can need several seconds to connect and load a track.
const START_LIMIT: Duration = Duration::from_secs(30);

type Answer = Result<Value, String>;

/// A closed output, such as `| head`, must not lose the work already done.
pub fn print(value: &Value) {
    let mut out = std::io::stdout();
    let text = if out.is_terminal() {
        format!("{value:#}\n")
    } else {
        format!("{value}\n")
    };
    let _ = out.write_all(text.as_bytes());
}

fn answer(value: impl Serialize) -> Answer {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn done(_: ()) -> Value {
    json!({ "ok": true })
}

fn read<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))
}

fn report(progress: Progress) {
    crate::events::write(json!({ "event": "playlist-progress", "data": progress }));
}

impl Session {
    /// Runs a single command and stays until what it started is finished.
    pub async fn run_to_end(&self, command: &Command) -> Result<(), String> {
        let value = self.run(command).await?;
        match command {
            Command::Play(_) if value != json!(PlayOutcome::Started) => {
                print(&value);
                return Err("Playback needs Spotify access. Run `spotify connect` or `spotify authorize-playback` first.".into());
            }
            Command::Play(_) => self.wait().await?,
            Command::Lastfm(Lastfm::Finish | Lastfm::Sync)
            | Command::Import(
                Import::Start { .. }
                | Import::Accept { .. }
                | Import::Retry { .. }
                | Import::AcceptAll { preview: false },
            ) => {
                self.wait().await?;
                print(&answer(self.services.import_state().await?)?);
                return Ok(());
            }
            _ => {}
        }
        print(&value);
        Ok(())
    }

    /// Waits for playback to stop and the importer to finish. Fails if either
    /// ran into a problem.
    pub async fn wait(&self) -> Result<(), String> {
        self.services.import_finished().await;
        let mut player = self.player.subscribe();
        let last = player
            .wait_for(Player::is_finished)
            .await
            .map_err(|error| error.to_string())?;
        last.problem.clone().map_or(Ok(()), Err)
    }

    /// Call before starting work that `wait` should judge.
    fn forget_problem(&self) {
        self.player.send_modify(|player| player.problem = None);
    }

    pub fn status(&self) -> Answer {
        answer(&self.player.borrow().state)
    }

    pub async fn run(&self, command: &Command) -> Answer {
        let services = &self.services;
        match command {
            Command::Tracks(filter) => self.tracks(filter),
            Command::Track { id } => answer(services.track_info(*id).await?),
            Command::Values => answer(services.library.browse_snapshot(None).metadata_values(None)),
            Command::Genres => answer(retune_app::suggestions::genre_values(
                &services.library.read_snapshot(),
            )),
            Command::RateTrack { id, stars } => {
                services.click_track_star(*id, *stars).await.map(done)
            }
            Command::RateAlbum {
                artist,
                album,
                stars,
                source,
            } => services
                .rate_album(*source, artist.clone(), album.clone(), *stars)
                .await
                .map(done),
            Command::Enable { ids } => self.enable(ids, true).await,
            Command::Disable { ids } => self.enable(ids, false).await,
            Command::Edit(edit) => self.edit(edit).await,
            Command::Merge(command) => self.merge(command).await,
            Command::Remove { ids } => services.remove_tracks(ids.clone()).await.map(done),
            Command::Removed => answer(services.removed_tracks().await?),
            Command::Restore { uri } => {
                let id = services.restore_track(uri.clone()).await?;
                Ok(json!({ "id": id }))
            }
            Command::AddFiles { paths } => {
                answer(services.import_local_files(paths.clone()).await?)
            }
            Command::Artwork { uri, width, output } => {
                self.artwork(uri, *width, output.as_deref()).await
            }
            Command::Play(play) => self.play(play).await,
            Command::Toggle => services.toggle_playback().await.map(done),
            Command::Pause => services.set_playing(false).await.map(done),
            Command::Resume => services.set_playing(true).await.map(done),
            Command::Stop => services.stop().await.map(done),
            Command::Queue => {
                let index = services.playback.queue().await.index();
                let list = services.track_list(ListSource::Queue).await?;
                let tracks = (0..list.len()).filter_map(|row| list.get(row));
                Ok(json!({ "index": index, "tracks": tracks.collect::<Vec<_>>() }))
            }
            Command::Jump { position } => {
                let revision = services.playback.queue().await.revision();
                answer(services.play_queued(revision, *position).await?)
            }
            Command::Next => services.step(1).await.map(done),
            Command::Previous => services.step(-1).await.map(done),
            Command::Seek { seconds } => services.seek(*seconds).await.map(done),
            Command::Volume { percent } => {
                self.transport(TransportPreference::Volume(*percent)).await
            }
            Command::Repeat { mode } => self.transport(TransportPreference::Repeat(*mode)).await,
            Command::Shuffle { on } => self.transport(TransportPreference::Shuffle(*on)).await,
            Command::PendingPlay { cancel: true } => {
                services.playback.begin_play_intent();
                Ok(done(()))
            }
            Command::PendingPlay { cancel: false } => answer(services.playback.pending_prompt()),
            Command::Spotify(command) => self.spotify(command).await,
            Command::Playlist(command) => self.playlist(command).await,
            Command::Settings(command) => self.settings(command).await,
            Command::Backup(command) => self.backup(command).await,
            Command::Lastfm(command) => self.lastfm(command).await,
            Command::Import(command) => self.import(command).await,
        }
    }

    fn sort(&self, sort: Sort) -> TrackSort {
        TrackSort {
            column: sort.sort,
            desc: sort.desc,
            ignore_leading_the: self.services.settings.shared().ignore_leading_the,
        }
    }

    fn lookup(&self, filter: &Filter) -> BrowseRequest {
        BrowseRequest {
            source: filter.source,
            query: filter.query.clone(),
            known_revision: None,
            known_stats: None,
            sort: self.sort(filter.sort),
        }
    }

    fn tracks(&self, filter: &Filter) -> Answer {
        let snapshot = self.services.library.browse_snapshot(None);
        let request = self.lookup(filter);
        let reply = self
            .services
            .application
            .inspect(&snapshot, request, filter.selection());
        let Projection::Browse(view) = reply.view else {
            return Err("The library view is incomplete.".into());
        };
        let BrowseTracks::Tracks(rows) = &view.tracks else {
            return Err("The library view is incomplete.".into());
        };
        Ok(json!({
            "genres": view.facets.cats,
            "artists": view.facets.arts,
            "albums": view.facets.albs,
            "albumRating": view.album_rating,
            "counts": view.counts,
            "tracks": rows.iter().map(track).collect::<Vec<_>>(),
        }))
    }

    async fn enable(&self, ids: &[u64], enabled: bool) -> Answer {
        for id in ids {
            self.services.set_track_enabled(*id, enabled).await?;
        }
        Ok(done(()))
    }

    async fn edit(&self, edit: &Edit) -> Answer {
        let targets = match edit.ids[..] {
            [id] => GetInfoTargets::One(id),
            _ => GetInfoTargets::Batch(edit.ids.clone()),
        };
        let changes = GetInfoEdit {
            name: edit.name.clone(),
            art: edit.artist.clone(),
            alb: edit.album.clone(),
            cat: edit.genre.clone(),
            rating_change: (edit.clear_rating || edit.rating.is_some())
                .then_some(RatingChange { stars: edit.rating }),
        };
        self.services.edit_tracks(targets, changes).await.map(done)
    }

    async fn merge(&self, command: &Merge) -> Answer {
        let services = &self.services;
        match command {
            Merge::Preview { ids, target } => {
                answer(services.preview_merge(ids.clone(), target.clone()).await?)
            }
            Merge::Apply {
                ids,
                target,
                revision,
                edit,
            } => {
                let id = services
                    .merge_tracks(ids.clone(), target.clone(), read(edit)?, revision.clone())
                    .await?;
                Ok(json!({ "id": id }))
            }
            Merge::Undo { id } => services.undo_merge(*id).await.map(done),
        }
    }

    async fn artwork(&self, uri: &str, width: u32, output: Option<&Path>) -> Answer {
        Ok(match self.services.artwork(uri, width).await? {
            None => Value::Null,
            Some(Cover::Url(url)) => json!({ "url": url }),
            Some(Cover::Image(image)) => {
                if let Some(path) = output {
                    std::fs::write(path, &image.bytes).map_err(|error| error.to_string())?;
                }
                json!({ "mime": image.mime, "bytes": image.bytes.len(), "file": output })
            }
        })
    }

    async fn transport(&self, preference: TransportPreference) -> Answer {
        self.services.set_transport(preference).await.map(done)
    }

    async fn play(&self, play: &Play) -> Answer {
        let services = &self.services;
        let (queue, start) = match play {
            Play::Library { filter, start } => {
                let snapshot = services.library.browse_snapshot(None);
                let request = self.lookup(filter);
                let queue =
                    services
                        .application
                        .library_queue(&snapshot, request, filter.selection())?;
                (QueueRequest::Library(queue), *start)
            }
            Play::Playlist { id, sort, start } => {
                let mut queue = self.read_playlist(id, |reply| Ok(reply.queue)).await?;
                queue.positions = self.playlist_order(&queue, *sort).await?;
                (QueueRequest::Playlist(queue), *start)
            }
            Play::Tracks { tracks, start } => {
                (QueueRequest::Resources(self.resources(tracks)?), *start)
            }
        };
        self.forget_problem();
        self.set_starting(true);
        let outcome = services.play(PlayRequest { queue, start }, None).await;
        if !matches!(outcome, Ok(PlayOutcome::Started)) {
            self.set_starting(false);
            return answer(outcome?);
        }
        // Playback starts in the background and reports when it has.
        let mut player = self.player.subscribe();
        let started = player.wait_for(|now| !now.starting || now.problem.is_some());
        let started = tokio::time::timeout(START_LIMIT, started)
            .await
            .map(|now| now.map(|now| now.problem.clone()));
        self.set_starting(false);
        match started {
            Ok(Ok(None)) => answer(PlayOutcome::Started),
            Ok(Ok(Some(problem))) => Err(problem),
            _ => Err("Playback has not started.".into()),
        }
    }

    fn set_starting(&self, starting: bool) {
        self.player.send_modify(|player| player.starting = starting);
    }

    fn resources(&self, tracks: &[String]) -> Result<Vec<PlaybackResource>, String> {
        // Tracks outside the library still need distinct IDs in the queue.
        const OUTSIDE_LIBRARY: u64 = 1 << 40;
        let library = self.services.library.read_snapshot();
        let resource = |(index, text): (usize, &String)| match text.parse() {
            Ok(id) => {
                let track = library
                    .get(TrackId(id))
                    .ok_or_else(|| format!("unknown track id {id}"))?;
                Ok(PlaybackResource {
                    id,
                    uri: track.uri.clone(),
                })
            }
            Err(_) => Ok(PlaybackResource {
                id: library
                    .get_by_uri(text)
                    .map_or(OUTSIDE_LIBRARY + index as u64, |track| track.id.0),
                uri: text.clone(),
            }),
        };
        tracks.iter().enumerate().map(resource).collect()
    }

    async fn read_playlist<T: Send + 'static>(
        &self,
        id: &str,
        read: impl FnOnce(PlaylistTracksReply<'_>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        self.services
            .playlist_tracks(id.to_owned(), None, None, |_| {}, read)
            .await
    }

    /// The sorted positions, or none in the playlist's own order.
    async fn playlist_order(
        &self,
        queue: &PlaylistQueue,
        sort: Sort,
    ) -> Result<Option<Vec<usize>>, String> {
        if sort.sort.is_none() {
            return Ok(None);
        }
        let order = self
            .services
            .playlist_order(queue.clone(), self.sort(sort))
            .await?;
        Ok(Some(order.into_iter().map(|at| at as usize).collect()))
    }

    async fn spotify(&self, command: &Spotify) -> Answer {
        let services = &self.services;
        match command {
            Spotify::State => answer(services.connection().await?),
            Spotify::Connect => services.connect_spotify().await.map(done),
            Spotify::AuthorizePlayback => services.authorize_spotify_playback().await.map(done),
            Spotify::Disconnect => services.disconnect_spotify().await.map(done),
            Spotify::Sync => {
                services.sync_spotify().await?;
                answer(services.sync_status().await?)
            }
            Spotify::SyncStatus => answer(services.sync_status().await?),
            Spotify::Search { query, offset } => {
                answer(services.search_spotify(query, *offset).await?)
            }
            Spotify::Album { uri } => answer(services.spotify_album(uri).await?),
            Spotify::Artist { id } => answer(services.spotify_artist(id).await?),
            Spotify::ArtistAlbums { id, offset } => {
                answer(services.spotify_artist_albums(id, *offset).await?)
            }
            Spotify::Following { id } => {
                let following = services.follows_artist(id).await?;
                Ok(json!({ "following": following }))
            }
            Spotify::Follow { id } => services.follow_artist(id, true).await.map(done),
            Spotify::Unfollow { id } => services.follow_artist(id, false).await.map(done),
            Spotify::SaveAlbum { uri, name, artist } => services
                .save_spotify_album(uri, name, artist)
                .await
                .map(done),
            Spotify::UnsaveAlbum { uri } => {
                services.unsave_spotify_album(uri.clone()).await.map(done)
            }
            Spotify::SaveTracks { uris } => {
                let ids = services.save_spotify_tracks(uris.clone()).await?;
                Ok(json!({ "ids": ids }))
            }
            Spotify::UnsaveTrack { uri } => {
                services.unsave_spotify_track(uri.clone()).await.map(done)
            }
            Spotify::Destination { uri, to } => answer(services.track_destination(uri, *to).await?),
        }
    }

    async fn playlist(&self, command: &Playlist) -> Answer {
        let services = &self.services;
        match command {
            Playlist::List { uris } => answer(services.list_playlists(uris).await?),
            Playlist::Tracks { id, sort } => {
                let read = |reply: PlaylistTracksReply<'_>| {
                    let rows = reply.rows.unwrap_or_default();
                    let rows = rows.iter().enumerate().map(|(position, row)| {
                        let mut row = playlist_row(row)?;
                        row["position"] = position.into();
                        Ok(row)
                    });
                    Ok((reply.queue, rows.collect::<Result<Vec<_>, String>>()?))
                };
                let (queue, mut rows) = self.read_playlist(id, read).await?;
                if let Some(order) = self.playlist_order(&queue, *sort).await? {
                    rows = order.iter().map(|&at| rows[at].take()).collect();
                }
                answer(rows)
            }
            Playlist::Create { name } => answer(services.create_playlist(name).await?),
            Playlist::Delete { id } => services.unfollow_playlist(id).await.map(done),
            Playlist::Add { id, uris } => {
                services.add_to_playlist(id, uris.clone()).await.map(done)
            }
            Playlist::AddAlbum { id, album, label } => services
                .add_album_to_playlist(id, album.clone(), label.as_deref())
                .await
                .map(done),
            Playlist::Move {
                id,
                from,
                before,
                count,
            } => services
                .move_in_playlist(id, *from, *before, *count)
                .await
                .map(done),
            Playlist::Remove { id, positions } => {
                services.remove_from_playlist(id, positions).await.map(done)
            }
            Playlist::Order { ids } => services.reorder_playlists(ids).await.map(done),
            Playlist::ShadowCandidates => answer(services.shadow_candidates().await?),
            Playlist::Shadow { id, account } => services
                .shadow_playlist(id.clone(), account.clone(), report)
                .await
                .map(done),
            Playlist::StopShadowing { id } => services.stop_shadowing(id.clone()).await.map(done),
            Playlist::RefreshShadows { id, force } => services
                .refresh_shadows(id.clone(), *force, report)
                .await
                .map(done),
        }
    }

    async fn settings(&self, command: &Settings) -> Answer {
        let services = &self.services;
        let bitrate = || services.settings.shared().streaming_bitrate;
        match command {
            Settings::Show => {}
            Settings::Set { json } => services.update_settings(read(json)?).await?,
            Settings::CacheUsage => {
                return answer(services.playback.audio_cache_usage(bitrate()).await?)
            }
            Settings::ClearCache {
                only_other_qualities,
            } => {
                let usage = services
                    .playback
                    .clear_audio_cache(bitrate(), *only_other_qualities, bitrate)
                    .await?;
                return answer(usage);
            }
        }
        answer(SettingsView::from(services.settings.shared().as_ref()))
    }

    async fn backup(&self, command: &Backup) -> Answer {
        let services = &self.services;
        let (file, replace) = match command {
            Backup::Export { file } => {
                return services.export_backup(file.clone()).await.map(done);
            }
            Backup::Merge { file } => (file, false),
            // The argument parser insists on `--yes`.
            Backup::Replace { file, yes: _ } => (file, true),
        };
        let backup = services.read_backup(file.clone(), replace).await?;
        let tracks = backup.track_count();
        services.apply_backup(backup).await?;
        Ok(json!({ "tracks": tracks }))
    }

    async fn lastfm(&self, command: &Lastfm) -> Answer {
        let services = &self.services;
        match command {
            Lastfm::State => answer(services.lastfm.state().await),
            Lastfm::Connect => answer(services.connect_lastfm().await?),
            Lastfm::Finish => {
                self.forget_problem();
                answer(services.finish_lastfm().await?)
            }
            Lastfm::Disconnect => answer(services.lastfm.disconnect().await?),
            Lastfm::Sync => {
                self.forget_problem();
                answer(services.sync_plays().await?)
            }
            Lastfm::SyncStatus => answer(services.lastfm_import.sync_status().await),
        }
    }

    async fn import(&self, command: &Import) -> Answer {
        let services = &self.services;
        match command {
            Import::Start { defaults } => {
                let defaults = defaults.as_deref().map(read).transpose()?;
                self.forget_problem();
                answer(services.start_import(defaults).await?)
            }
            Import::State => answer(services.import_state().await?),
            Import::Queue { cursor, limit } => {
                answer(services.import_queue(*cursor, *limit as usize).await?)
            }
            Import::QueueView { request } => {
                let window = services.import_queue_window(read(request)?).await?;
                answer(window.ok_or("Nothing to review, or this revision has expired.")?)
            }
            Import::Page { batch, prepare } => {
                answer(services.import_page(batch.key(), *prepare).await?)
            }
            Import::Combine { batches } => answer(services.combine_import_batches(batches).await?),
            Import::Rename { batch, name } => services
                .rename_import_batch(batch.key(), name)
                .await
                .map(done),
            Import::Review { batch, action } => {
                answer(services.review_import_batch(batch.key(), *action).await?)
            }
            Import::Options { batch, json } => services
                .set_import_options(batch.key(), read(json)?)
                .await
                .map(done),
            Import::CountMode { uri, mode } => {
                answer(services.set_import_count_mode(uri, *mode).await?)
            }
            Import::SearchTerms { show } => answer(services.show_import_search_terms(*show).await?),
            Import::Select { batch, matches } => {
                let selections = matches
                    .iter()
                    .map(|(id, uri)| ImportMatchSelection {
                        id: id.clone(),
                        uri: uri.clone(),
                    })
                    .collect();
                answer(services.select_import_matches(*batch, selections).await?)
            }
            Import::SearchAlbums {
                batch,
                artist,
                query,
            } => answer(services.search_import_albums(*batch, artist, query).await?),
            Import::PreviewAlbum(album) => answer(
                services
                    .try_import_album(album.batch, &album.artist, &album.uri, false)
                    .await?,
            ),
            Import::AddAlbum(album) => answer(
                services
                    .try_import_album(album.batch, &album.artist, &album.uri, true)
                    .await?,
            ),
            Import::RemoveAlbum(album) => answer(
                services
                    .remove_import_album(album.batch, &album.artist, &album.uri)
                    .await?,
            ),
            Import::IncludeAlbum { album, include } => answer(
                services
                    .set_import_album_included(album.batch, &album.artist, &album.uri, *include)
                    .await?,
            ),
            Import::MatchSeveral(batch) => {
                answer(services.activate_import_collection(batch.key()).await?)
            }
            Import::ChangeTrack { batch, row, query } => {
                answer(services.change_import_track(*batch, row, query).await?)
            }
            Import::ChangeAlbum { batch, row, query } => {
                let page = services.change_import_album(*batch, row, query, |_| {});
                answer(page.await?)
            }
            Import::Accept {
                batch,
                row,
                archive_rest,
                options,
            } => {
                let page = services
                    .import_page(batch.key(), false)
                    .await?
                    .ok_or("This batch no longer exists.")?;
                let rows = if row.is_empty() {
                    let matched = page.draft.mapped.iter();
                    matched
                        .map(|&index| page.rows[index].source.stable_id.clone())
                        .collect()
                } else {
                    row.clone()
                };
                let options = match options {
                    Some(json) => read(json)?,
                    None => page.controls,
                };
                self.forget_problem();
                let receipt = services
                    .apply_import(batch.key(), &rows, true, *archive_rest, options, None)
                    .await?;
                answer(receipt)
            }
            Import::Retry { batch } => {
                self.forget_problem();
                answer(services.retry_import(*batch).await?)
            }
            Import::AcceptAll { preview: true } => answer(services.prepare_accept_all().await?),
            Import::AcceptAll { preview: false } => {
                self.forget_problem();
                answer(services.accept_all_imports().await?)
            }
        }
    }
}

fn track(row: TrackView) -> Value {
    json!({
        "id": row.id, "uri": row.uri, "name": row.name, "artist": row.art, "album": row.alb,
        "genre": row.cat, "disc": row.disc_no, "track": row.track_no,
        "durationSecs": row.duration_secs, "enabled": row.enabled, "playCount": row.play_count,
        "lastPlayedAt": row.last_played_at, "addedAt": row.added_at,
        "releaseDate": row.release_date, "kind": row.kind, "bitrateKbps": row.bitrate_kbps,
        "genreEdited": row.overridden, "isLocal": row.is_local, "rating": row.rating,
    })
}

/// Tracks outside the library travel as a compact list to the desktop window.
fn playlist_row(row: &PlaylistRow) -> Answer {
    match row {
        PlaylistRow::Catalog(id) => Ok(json!({ "id": id })),
        PlaylistRow::Full(track) => answer(track),
        PlaylistRow::External(track) => Ok(json!({
            "uri": track.0, "name": track.1, "art": track.2, "alb": track.3,
            "durationSecs": track.4, "discNo": track.5, "trackNo": track.6,
            "releaseDate": track.7,
        })),
    }
}
