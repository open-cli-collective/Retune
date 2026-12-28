//! The media keys, and what the system shows as playing. For frontends with an
//! event loop, which macOS needs for this.
use crate::message::UserMessage;
use crate::{artwork::Cover, playback::PlayerStateEvent, services::Services, tasks};
use base64::{engine::general_purpose::STANDARD, Engine};
use playwire::{Event, MediaControls, PlaybackState, PlayerConfig, Track};
use retune_audio::Artwork;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// Keep it for as long as the player is there. It carries out what the user
/// presses, and reports failures as `AppEvent::OperationError`.
pub struct MediaKeys {
    services: Arc<Services>,
    controls: Option<Arc<Mutex<Controls>>>,
}

struct Controls {
    system: MediaControls,
    shown: Shown,
}

#[derive(Default)]
struct Shown {
    metadata_key: Option<MetadataKey>,
    playback: PlaybackState,
}

type MetadataKey = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u64>,
);

impl MediaKeys {
    /// Call it on the main thread. Windows needs the handle (`HWND`) of the
    /// player's window, and nothing else does.
    pub fn new(services: &Arc<Services>, window: Option<u64>) -> Self {
        let pressed = Arc::clone(services);
        let controls = player_config(window).and_then(|config| {
            MediaControls::new(config, move |event| {
                let Some(control) = media_control(event) else {
                    return;
                };
                let services = Arc::clone(&pressed);
                tasks::spawn(async move {
                    if let Err(error) = control.apply(&services).await {
                        services.notify_error(error);
                    }
                });
            })
            .map_err(|error| error.to_string())
        });
        let controls = controls
            .inspect_err(|error| log::warn!("Media key setup failed: {error}"))
            .ok()
            .map(|system| {
                Arc::new(Mutex::new(Controls {
                    system,
                    shown: Shown::default(),
                }))
            });
        Self {
            services: Arc::clone(services),
            controls,
        }
    }

    /// Call it with every `AppEvent::Player`.
    pub fn update(&self, event: &PlayerStateEvent) {
        let Some(controls) = &self.controls else {
            return;
        };
        let changed = controls
            .lock()
            .expect("media controls poisoned")
            .show(event);
        let Some(uri) = event.uri.clone().filter(|_| changed) else {
            return;
        };
        // A slow lookup must not keep the keys after the player is gone.
        let (services, controls) = (Arc::clone(&self.services), Arc::downgrade(controls));
        let key = metadata_key(event);
        tasks::spawn(async move {
            let url = match services.artwork(&uri, 300).await {
                Ok(Some(Cover::Url(url))) => url,
                Ok(Some(Cover::Image(image))) => {
                    match tasks::spawn_blocking(move || data_url(&image)).await {
                        Ok(url) => url,
                        Err(error) => return log::warn!("Media artwork failed: {error}"),
                    }
                }
                _ => return,
            };
            if let Some(controls) = controls.upgrade() {
                let mut controls = controls.lock().expect("media controls poisoned");
                controls.show_artwork(&key, url);
            }
        });
    }
}

impl Controls {
    /// Returns whether this is another track.
    fn show(&mut self, event: &PlayerStateEvent) -> bool {
        let changed = self.shown.update(event);
        if let Err(error) = self.system.set_state(&self.shown.playback) {
            log::warn!("Media controls update failed: {error}");
            // The next update then shows all of it again.
            self.shown = Shown::default();
            return false;
        }
        changed
    }

    fn show_artwork(&mut self, key: &Option<MetadataKey>, url: String) {
        // Another track can play by now.
        if self.shown.metadata_key != *key {
            return;
        }
        let Some(track) = &mut self.shown.playback.track else {
            return;
        };
        track.artwork_url = url;
        if let Err(error) = self.system.set_state(&self.shown.playback) {
            log::warn!("Media artwork update failed: {error}");
        }
    }
}

impl Shown {
    /// Returns whether this is another track.
    fn update(&mut self, event: &PlayerStateEvent) -> bool {
        let metadata_key = metadata_key(event);
        let mut playback = playback_state(event);
        let changed = self.metadata_key != metadata_key;
        if !changed {
            // Keeps the artwork, which is looked up once for a track. It can be
            // megabytes, and this runs every second, so it is not copied.
            playback.track = self.playback.track.take();
        }
        *self = Self {
            metadata_key,
            playback,
        };
        changed
    }
}

fn data_url(artwork: &Artwork) -> String {
    let mime = artwork.mime.as_deref();
    let mime = mime.unwrap_or("application/octet-stream");
    let mut url = String::with_capacity(13 + mime.len() + artwork.bytes.len().div_ceil(3) * 4);
    url.push_str("data:");
    url.push_str(mime);
    url.push_str(";base64,");
    STANDARD.encode_string(&artwork.bytes, &mut url);
    url
}

#[cfg(target_os = "windows")]
fn player_config(window: Option<u64>) -> Result<PlayerConfig, String> {
    window
        .filter(|window| *window != 0)
        .map(|window| common_player_config().hwnd(window))
        .ok_or_else(|| "the player's window has no handle".into())
}

#[cfg(not(target_os = "windows"))]
fn player_config(_window: Option<u64>) -> Result<PlayerConfig, String> {
    Ok(common_player_config())
}

fn common_player_config() -> PlayerConfig {
    let mut config = PlayerConfig::new("Retune").desktop_entry("retune");
    config.bus_name = "retune".into();
    config
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MediaControl {
    SetPlaying(bool),
    Toggle,
    Stop,
    Next,
    Previous,
    Seek(u64),
}

impl MediaControl {
    async fn apply(self, services: &Arc<Services>) -> Result<(), UserMessage> {
        match self {
            Self::SetPlaying(playing) => services.set_playing(playing).await,
            Self::Toggle => services.toggle_playback().await,
            Self::Stop => services.stop().await,
            Self::Next => services.step(1).await,
            Self::Previous => services.step(-1).await,
            Self::Seek(seconds) => services.seek(seconds).await,
        }
    }
}

fn media_control(event: Event) -> Option<MediaControl> {
    Some(match event {
        Event::Play => MediaControl::SetPlaying(true),
        Event::Pause => MediaControl::SetPlaying(false),
        Event::PlayPause => MediaControl::Toggle,
        Event::Stop => MediaControl::Stop,
        Event::Next => MediaControl::Next,
        Event::Previous => MediaControl::Previous,
        Event::SeekTo(position) => MediaControl::Seek(position.as_secs()),
        _ => return None,
    })
}

fn metadata_key(event: &PlayerStateEvent) -> Option<MetadataKey> {
    has_track(event).then(|| {
        (
            event.uri.clone(),
            event.name.clone(),
            event.art.clone(),
            event.alb.clone(),
            event.duration_secs,
        )
    })
}

fn has_track(event: &PlayerStateEvent) -> bool {
    event.track_id.is_some() || event.name.is_some()
}

fn playback_state(event: &PlayerStateEvent) -> PlaybackState {
    PlaybackState {
        track: has_track(event).then(|| Track {
            id: event
                .uri
                .clone()
                .or_else(|| event.track_id.map(|id| id.to_string()))
                .or_else(|| event.name.clone())
                .unwrap_or_default(),
            title: event.name.clone().unwrap_or_default(),
            artists: event.art.clone().into_iter().collect(),
            album: event.alb.clone().unwrap_or_default(),
            ..Track::default()
        }),
        playing: event.is_playing,
        position: Duration::from_secs(event.elapsed),
        duration: event.duration_secs.map(Duration::from_secs),
        volume: 1.0,
        shuffle: event.shuffle,
        ..PlaybackState::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(track_id: Option<u64>, name: Option<&str>, is_playing: bool) -> PlayerStateEvent {
        PlayerStateEvent {
            track_id,
            uri: track_id.map(|id| format!("spotify:track:{id}")),
            elapsed: 42,
            is_playing,
            name: name.map(str::to_owned),
            ..PlayerStateEvent::default()
        }
    }

    #[test]
    fn maps_playback_state() {
        assert_eq!(
            playback_state(&event(None, None, false)),
            PlaybackState {
                position: Duration::from_secs(42),
                volume: 1.0,
                ..PlaybackState::default()
            }
        );
        let playing = playback_state(&event(Some(1), Some("Track"), true));
        assert!(playing.playing);
        assert_eq!(playing.position, Duration::from_secs(42));
        assert_eq!(playing.track.unwrap().title, "Track");

        let paused = playback_state(&event(Some(1), Some("Track"), false));
        assert!(!paused.playing);
        assert!(paused.track.is_some());
    }

    #[test]
    fn preserves_explicit_media_control_intent() {
        assert!(matches!(
            media_control(Event::Play),
            Some(MediaControl::SetPlaying(true))
        ));
        assert!(matches!(
            media_control(Event::Pause),
            Some(MediaControl::SetPlaying(false))
        ));
        assert!(matches!(
            media_control(Event::PlayPause),
            Some(MediaControl::Toggle)
        ));
        assert!(matches!(
            media_control(Event::Stop),
            Some(MediaControl::Stop)
        ));
        assert!(matches!(
            media_control(Event::SeekTo(Duration::from_secs(17))),
            Some(MediaControl::Seek(17))
        ));
    }

    #[test]
    fn artwork_stays_until_another_track_plays() {
        let artwork = |shown: &Shown| shown.playback.track.clone().unwrap().artwork_url;
        let mut shown = Shown::default();
        assert!(shown.update(&event(Some(1), Some("Track"), true)));
        shown.playback.track.as_mut().unwrap().artwork_url = "cover".into();

        assert!(!shown.update(&event(Some(1), Some("Track"), false)));
        assert!(!shown.playback.playing);
        assert_eq!(artwork(&shown), "cover");

        assert!(shown.update(&event(Some(2), Some("Other"), true)));
        assert_eq!(artwork(&shown), "");
    }

    #[test]
    fn local_covers_become_data_urls() {
        let image = Artwork {
            mime: Some("image/png".into()),
            bytes: vec![1, 2, 3],
        };
        assert_eq!(data_url(&image), "data:image/png;base64,AQID");
    }

    #[test]
    fn keys_metadata_by_track_fields() {
        assert_eq!(metadata_key(&event(None, None, false)), None);

        let first = event(Some(1), Some("Track"), true);
        let renamed = event(Some(1), Some("Renamed"), true);
        let mut progressed = first.clone();
        progressed.elapsed += 1;

        assert_ne!(metadata_key(&first), metadata_key(&renamed));
        assert_eq!(metadata_key(&first), metadata_key(&progressed));
    }

    #[test]
    fn preserves_player_identity() {
        let config = common_player_config();

        assert_eq!(config.identity, "Retune");
        assert_eq!(config.bus_name, "retune");
        assert_eq!(config.desktop_entry, "retune");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn builds_platform_config_only_for_non_null_hwnd() {
        let hwnd = 0x1234;
        let config = player_config(Some(hwnd)).expect("non-zero HWND");

        assert_eq!(config.hwnd, Some(hwnd));
        assert!(player_config(Some(0)).is_err());
        assert!(player_config(None).is_err());
    }
}
