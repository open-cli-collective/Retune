//! Persisted settings, public preferences, migration and patch semantics.
use crate::message::{MessageCode, UserMessage};
use crate::playback::{PlaybackBackend, RepeatMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_SETTINGS_PATCH_STRING_BYTES: usize = 4 * 1024;
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmScrobblingProfile {
    pub username: String,
    pub started_at: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    #[serde(default)]
    pub language: Option<String>,
    pub zoom: f64,
    pub zebra: bool,
    #[serde(default)]
    pub pl_collapsed: bool,
    #[serde(default = "default_true")]
    pub browser_visible: bool,
    #[serde(default)]
    pub browser_panes: BrowserPanes,
    pub column_order: Vec<String>,
    #[serde(default)]
    pub column_widths: BTreeMap<String, u32>,
    #[serde(default)]
    pub hidden_columns: Vec<String>,
    #[serde(default)]
    pub playlist_hidden_columns: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub playlist_column_orders: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub playlist_column_widths: BTreeMap<String, BTreeMap<String, u32>>,
    #[serde(default)]
    pub sort_column: Option<String>,
    #[serde(default)]
    pub sort_desc: bool,
    #[serde(default)]
    pub ignore_leading_the: bool,
    pub auto_add_spotify_library: bool,
    #[serde(default = "default_true")]
    pub auto_connect: bool,
    #[serde(default)]
    pub spotify_client_id: String,
    #[serde(default)]
    pub spotify_sync_completed: bool,
    #[serde(default)]
    pub last_full_sync: Option<u64>,
    #[serde(default)]
    pub next_spotify_sync: Option<u64>,
    #[serde(default)]
    pub playback_backend: PlaybackBackend,
    #[serde(default)]
    pub repeat: RepeatMode,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default = "default_volume")]
    pub volume: u8,
    #[serde(default = "default_streaming_bitrate")]
    pub streaming_bitrate: u16,
    #[serde(default)]
    pub normalize_volume: bool,
    #[serde(default = "default_true")]
    pub gapless: bool,
    #[serde(default = "default_audio_cache_gb")]
    pub audio_cache_gb: u16,
    #[serde(default = "default_play_threshold_percent")]
    pub play_threshold_percent: u8,
    #[serde(default = "default_true")]
    pub lastfm_scrobbling: bool,
    #[serde(default)]
    pub lastfm_scrobbling_profile: Option<LastFmScrobblingProfile>,
    /// The program that opens, when several frontends are installed.
    #[serde(default)]
    pub frontend: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub theme: Theme,
    /// The language chosen for the interface, usually a tag such as `pt-BR`.
    /// Without one, use the system's. Every frontend reads it for itself:
    /// Retune only keeps it.
    pub language: Option<String>,
    pub zoom: f64,
    pub zebra: bool,
    pub pl_collapsed: bool,
    pub browser_visible: bool,
    pub browser_panes: BrowserPanes,
    pub column_order: Vec<String>,
    pub column_widths: BTreeMap<String, u32>,
    pub hidden_columns: Vec<String>,
    pub playlist_hidden_columns: BTreeMap<String, Vec<String>>,
    pub playlist_column_orders: BTreeMap<String, Vec<String>>,
    pub playlist_column_widths: BTreeMap<String, BTreeMap<String, u32>>,
    pub sort_column: Option<String>,
    pub sort_desc: bool,
    pub ignore_leading_the: bool,
    pub auto_add_spotify_library: bool,
    pub auto_connect: bool,
    pub spotify_client_id: String,
    pub playback_backend: PlaybackBackend,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub volume: u8,
    pub streaming_bitrate: u16,
    pub normalize_volume: bool,
    pub gapless: bool,
    pub audio_cache_gb: u16,
    pub play_threshold_percent: u8,
    pub lastfm_scrobbling: bool,
}

impl SettingsView {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            theme: settings.theme,
            language: settings.language.clone(),
            zoom: settings.zoom,
            zebra: settings.zebra,
            pl_collapsed: settings.pl_collapsed,
            browser_visible: settings.browser_visible,
            browser_panes: settings.browser_panes,
            column_order: settings.column_order.clone(),
            column_widths: settings.column_widths.clone(),
            hidden_columns: settings.hidden_columns.clone(),
            playlist_hidden_columns: settings.playlist_hidden_columns.clone(),
            playlist_column_orders: settings.playlist_column_orders.clone(),
            playlist_column_widths: settings.playlist_column_widths.clone(),
            sort_column: settings.sort_column.clone(),
            sort_desc: settings.sort_desc,
            ignore_leading_the: settings.ignore_leading_the,
            auto_add_spotify_library: settings.auto_add_spotify_library,
            auto_connect: settings.auto_connect,
            spotify_client_id: settings.spotify_client_id.clone(),
            playback_backend: settings.playback_backend,
            repeat: settings.repeat,
            shuffle: settings.shuffle,
            volume: settings.volume,
            streaming_bitrate: settings.streaming_bitrate,
            normalize_volume: settings.normalize_volume,
            gapless: settings.gapless,
            audio_cache_gb: settings.audio_cache_gb,
            play_threshold_percent: settings.play_threshold_percent,
            lastfm_scrobbling: settings.lastfm_scrobbling,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingsPatch {
    pub theme: Option<Theme>,
    #[serde(deserialize_with = "present_nullable")]
    pub language: Option<Option<String>>,
    pub zoom: Option<f64>,
    pub zebra: Option<bool>,
    pub pl_collapsed: Option<bool>,
    pub browser_visible: Option<bool>,
    pub browser_panes: Option<BrowserPanes>,
    pub column_order: Option<Vec<String>>,
    pub column_widths: Option<BTreeMap<String, u32>>,
    pub hidden_columns: Option<Vec<String>>,
    pub playlist_hidden_columns: Option<BTreeMap<String, Vec<String>>>,
    pub playlist_column_orders: Option<BTreeMap<String, Vec<String>>>,
    pub playlist_column_widths: Option<BTreeMap<String, BTreeMap<String, u32>>>,
    #[serde(deserialize_with = "present_nullable")]
    pub sort_column: Option<Option<String>>,
    pub sort_desc: Option<bool>,
    pub ignore_leading_the: Option<bool>,
    pub auto_add_spotify_library: Option<bool>,
    pub auto_connect: Option<bool>,
    pub spotify_client_id: Option<String>,
    pub playback_backend: Option<PlaybackBackend>,
    pub streaming_bitrate: Option<u16>,
    pub normalize_volume: Option<bool>,
    pub gapless: Option<bool>,
    pub audio_cache_gb: Option<u16>,
    pub play_threshold_percent: Option<u8>,
    pub lastfm_scrobbling: Option<bool>,
}

fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

impl SettingsPatch {
    pub(crate) fn validate(&self) -> Result<(), UserMessage> {
        fn string(label: &str, value: &str) -> Result<(), UserMessage> {
            (value.len() <= MAX_SETTINGS_PATCH_STRING_BYTES)
                .then_some(())
                .ok_or_else(|| MessageCode::TextTooLong.saying(format!("{label} is too long.")))
        }
        fn strings(label: &str, values: &[String]) -> Result<(), UserMessage> {
            values.iter().try_for_each(|value| string(label, value))
        }
        fn keys<V>(label: &str, values: &BTreeMap<String, V>) -> Result<(), UserMessage> {
            values.keys().try_for_each(|key| string(label, key))
        }

        if let Some(value) = &self.spotify_client_id {
            string("Spotify client ID", value)?;
        }
        for (label, value) in [
            ("Language", &self.language),
            ("Sort column", &self.sort_column),
        ] {
            if let Some(Some(value)) = value {
                string(label, value)?;
            }
        }
        for (label, values) in [
            ("Column order", self.column_order.as_deref()),
            ("Hidden columns", self.hidden_columns.as_deref()),
        ] {
            if let Some(values) = values {
                strings(label, values)?;
            }
        }
        if let Some(values) = &self.column_widths {
            keys("Column widths", values)?;
        }
        for (label, maps) in [
            ("Playlist hidden columns", &self.playlist_hidden_columns),
            ("Playlist column orders", &self.playlist_column_orders),
        ] {
            if let Some(maps) = maps {
                keys(label, maps)?;
                maps.values()
                    .try_for_each(|values| strings(label, values))?;
            }
        }
        if let Some(maps) = &self.playlist_column_widths {
            keys("Playlist column widths", maps)?;
            for widths in maps.values() {
                keys("Playlist column widths", widths)?;
            }
        }
        Ok(())
    }

    pub(crate) fn apply(self, settings: &mut Settings) {
        macro_rules! set {
            ($($field:ident),+ $(,)?) => {
                $(if let Some(value) = self.$field { settings.$field = value; })+
            };
        }
        set!(
            theme,
            language,
            zoom,
            zebra,
            pl_collapsed,
            browser_visible,
            browser_panes,
            column_order,
            column_widths,
            hidden_columns,
            playlist_hidden_columns,
            playlist_column_orders,
            playlist_column_widths,
            sort_column,
            sort_desc,
            ignore_leading_the,
            auto_add_spotify_library,
            auto_connect,
            spotify_client_id,
            playback_backend,
            streaming_bitrate,
            normalize_volume,
            gapless,
            audio_cache_gb,
            play_threshold_percent,
            lastfm_scrobbling,
        );
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, schemars::JsonSchema)]
pub struct BrowserPanes {
    pub cat: bool,
    pub art: bool,
    pub alb: bool,
}

impl Default for BrowserPanes {
    fn default() -> Self {
        Self {
            cat: true,
            art: true,
            alb: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_volume() -> u8 {
    62
}

fn default_streaming_bitrate() -> u16 {
    320
}

fn default_audio_cache_gb() -> u16 {
    2
}

fn default_play_threshold_percent() -> u8 {
    100
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    System,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            language: None,
            zoom: 1.0,
            zebra: true,
            pl_collapsed: false,
            browser_visible: true,
            browser_panes: BrowserPanes::default(),
            column_order: Self::COLUMNS.map(String::from).to_vec(),
            column_widths: BTreeMap::new(),
            hidden_columns: Self::OPTIONAL_COLUMNS.map(String::from).to_vec(),
            playlist_hidden_columns: BTreeMap::new(),
            playlist_column_orders: BTreeMap::new(),
            playlist_column_widths: BTreeMap::new(),
            sort_column: None,
            sort_desc: false,
            ignore_leading_the: false,
            auto_add_spotify_library: true,
            auto_connect: true,
            spotify_client_id: String::new(),
            spotify_sync_completed: false,
            last_full_sync: None,
            next_spotify_sync: None,
            playback_backend: PlaybackBackend::default(),
            repeat: RepeatMode::default(),
            shuffle: false,
            volume: default_volume(),
            streaming_bitrate: default_streaming_bitrate(),
            normalize_volume: false,
            gapless: true,
            audio_cache_gb: default_audio_cache_gb(),
            play_threshold_percent: default_play_threshold_percent(),
            lastfm_scrobbling: true,
            lastfm_scrobbling_profile: None,
            frontend: String::new(),
        }
    }
}

impl Settings {
    pub const COLUMNS: [&'static str; 14] = [
        "track",
        "name",
        "artist",
        "album",
        "time",
        "plays",
        "rating",
        "genre",
        "disc",
        "kind",
        "bitrate",
        "lastPlayed",
        "added",
        "releaseDate",
    ];
    const LEGACY_DEFAULT_COLUMN_ORDER: [&'static str; 14] = [
        "name",
        "artist",
        "album",
        "disc",
        "track",
        "time",
        "rating",
        "genre",
        "plays",
        "kind",
        "bitrate",
        "lastPlayed",
        "added",
        "releaseDate",
    ];
    pub const PLAYLIST_COLUMNS: [&'static str; 14] = [
        "name",
        "artist",
        "album",
        "time",
        "rating",
        "plays",
        "genre",
        "disc",
        "kind",
        "bitrate",
        "lastPlayed",
        "added",
        "releaseDate",
        "track",
    ];
    const OPTIONAL_COLUMNS: [&'static str; 6] = [
        "disc",
        "kind",
        "bitrate",
        "lastPlayed",
        "added",
        "releaseDate",
    ];
    pub const PLAYLIST_OPTIONAL_COLUMNS: [&'static str; 7] = [
        "disc",
        "kind",
        "bitrate",
        "lastPlayed",
        "added",
        "releaseDate",
        "track",
    ];
    pub fn normalize(&mut self) {
        if self
            .column_order
            .iter()
            .map(String::as_str)
            .eq(Self::LEGACY_DEFAULT_COLUMN_ORDER)
        {
            self.column_order = Self::COLUMNS.map(String::from).to_vec();
        }
        self.column_order
            .retain(|column| Self::COLUMNS.contains(&column.as_str()));
        self.column_widths
            .retain(|column, _| Self::COLUMNS.contains(&column.as_str()));
        if self
            .sort_column
            .as_deref()
            .is_some_and(|column| !Self::COLUMNS.contains(&column))
        {
            self.sort_column = None;
        }
        if !self.column_order.iter().any(|column| column == "track") {
            self.column_order.insert(0, "track".into());
        }
        for column in Self::COLUMNS {
            if !self.column_order.iter().any(|item| item == column) {
                self.column_order.push(column.into());
                if Self::OPTIONAL_COLUMNS.contains(&column) {
                    self.hidden_columns.push(column.into());
                }
            }
        }
        Self::normalize_hidden_columns(&mut self.hidden_columns);
        for hidden_columns in self.playlist_hidden_columns.values_mut() {
            Self::normalize_playlist_hidden_columns(hidden_columns);
        }
        self.playlist_hidden_columns
            .retain(|_, hidden_columns| !Self::is_default_playlist_hidden(hidden_columns));
        for order in self.playlist_column_orders.values_mut() {
            Self::normalize_playlist_column_order(order);
        }
        self.playlist_column_orders
            .retain(|_, order| !Self::is_default_playlist_order(order));
        for widths in self.playlist_column_widths.values_mut() {
            widths.retain(|column, _| Self::PLAYLIST_COLUMNS.contains(&column.as_str()));
        }
        self.playlist_column_widths
            .retain(|_, widths| !widths.is_empty());
        if !matches!(self.play_threshold_percent, 50 | 75 | 90 | 100) {
            self.play_threshold_percent = default_play_threshold_percent();
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if !(0.7..=1.8).contains(&self.zoom) {
            return Err("settings zoom must be between 0.7 and 1.8");
        }
        if self.column_order.len() != Self::COLUMNS.len()
            || Self::COLUMNS.iter().any(|column| {
                self.column_order
                    .iter()
                    .filter(|item| item == column)
                    .count()
                    != 1
            })
        {
            return Err("settings columnOrder must contain each track column exactly once");
        }
        if !Self::hidden_columns_valid(&self.hidden_columns)
            || self
                .playlist_hidden_columns
                .values()
                .any(|columns| !Self::playlist_hidden_columns_valid(columns))
        {
            return Err("settings hiddenColumns must contain unique known columns other than name");
        }
        if self.playlist_column_orders.values().any(|order| {
            order.len() != Self::PLAYLIST_COLUMNS.len()
                || Self::PLAYLIST_COLUMNS
                    .iter()
                    .any(|column| order.iter().filter(|item| item.as_str() == *column).count() != 1)
        }) {
            return Err(
                "settings playlistColumnOrders must contain each playlist column exactly once",
            );
        }
        if self.playlist_column_widths.values().any(|widths| {
            widths.iter().any(|(column, width)| {
                !Self::PLAYLIST_COLUMNS.contains(&column.as_str()) || *width < 28
            })
        }) {
            return Err(
                "settings playlistColumnWidths must contain playlist columns at least 28px wide",
            );
        }
        if self
            .column_widths
            .iter()
            .any(|(column, width)| !Self::COLUMNS.contains(&column.as_str()) || *width < 28)
        {
            return Err("settings columnWidths must contain track columns at least 28px wide");
        }
        if self
            .sort_column
            .as_deref()
            .is_some_and(|column| !Self::COLUMNS.contains(&column))
        {
            return Err("settings sortColumn must be a track column");
        }
        if self.volume > 100 {
            return Err("settings volume must be between 0 and 100");
        }
        if !matches!(self.streaming_bitrate, 96 | 160 | 320) {
            return Err("settings streamingBitrate must be 96, 160, or 320");
        }
        if !(1..=500).contains(&self.audio_cache_gb) {
            return Err("settings audioCacheGb must be between 1 and 500");
        }
        if self
            .lastfm_scrobbling_profile
            .as_ref()
            .is_some_and(|profile| profile.username.trim().is_empty() || profile.started_at == 0)
        {
            return Err(
                "settings lastfmScrobblingProfile must have a username and positive startedAt",
            );
        }
        Ok(())
    }

    fn normalize_hidden_columns(columns: &mut Vec<String>) {
        columns.retain(|column| column != "name" && Self::COLUMNS.contains(&column.as_str()));
        columns.sort_by_key(|column| {
            Self::COLUMNS
                .iter()
                .position(|candidate| candidate == column)
                .unwrap_or(usize::MAX)
        });
        columns.dedup();
    }

    fn hidden_columns_valid(columns: &[String]) -> bool {
        columns.iter().all(|column| {
            column != "name"
                && Self::COLUMNS.contains(&column.as_str())
                && columns.iter().filter(|item| *item == column).count() == 1
        })
    }

    fn normalize_playlist_column_order(order: &mut Vec<String>) {
        let mut normalized = Vec::with_capacity(Self::PLAYLIST_COLUMNS.len());
        for column in order.drain(..) {
            if Self::PLAYLIST_COLUMNS.contains(&column.as_str()) && !normalized.contains(&column) {
                normalized.push(column);
            }
        }
        for column in Self::PLAYLIST_COLUMNS {
            if !normalized.iter().any(|item| item == column) {
                normalized.push(column.into());
            }
        }
        *order = normalized;
    }

    fn is_default_playlist_order(order: &[String]) -> bool {
        order.iter().map(String::as_str).eq(Self::PLAYLIST_COLUMNS)
    }

    fn is_default_playlist_hidden(columns: &[String]) -> bool {
        columns
            .iter()
            .map(String::as_str)
            .eq(Self::PLAYLIST_OPTIONAL_COLUMNS)
    }

    fn normalize_playlist_hidden_columns(columns: &mut Vec<String>) {
        columns
            .retain(|column| column != "name" && Self::PLAYLIST_COLUMNS.contains(&column.as_str()));
        columns.sort_by_key(|column| {
            Self::PLAYLIST_COLUMNS
                .iter()
                .position(|candidate| candidate == column)
                .unwrap_or(usize::MAX)
        });
        columns.dedup();
    }

    fn playlist_hidden_columns_valid(columns: &[String]) -> bool {
        columns.iter().all(|column| {
            column != "name"
                && Self::PLAYLIST_COLUMNS.contains(&column.as_str())
                && columns.iter().filter(|item| *item == column).count() == 1
        })
    }
}

pub fn reconcile_lastfm_scrobbling_profile(settings: &mut Settings, username: &str, now: u64) {
    if username.trim().is_empty()
        || settings
            .lastfm_scrobbling_profile
            .as_ref()
            .is_some_and(|profile| profile.username == username)
    {
        return;
    }
    settings.lastfm_scrobbling_profile = Some(LastFmScrobblingProfile {
        username: username.to_owned(),
        started_at: now,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_preserves_private_state_and_distinguishes_absent_from_clear() {
        let mut settings = Settings {
            sort_column: Some("artist".into()),
            next_spotify_sync: Some(123),
            ..Settings::default()
        };
        for (json, expected) in [
            (r#"{"zoom":1.2}"#, Some("artist")),
            (r#"{"sortColumn":null}"#, None),
        ] {
            let patch: SettingsPatch = serde_json::from_str(json).unwrap();
            patch.validate().unwrap();
            patch.apply(&mut settings);
            settings.normalize();
            settings.validate().unwrap();
            assert_eq!(settings.sort_column.as_deref(), expected);
            assert_eq!(settings.next_spotify_sync, Some(123));
        }
        let public = serde_json::to_value(SettingsView::new(&settings)).unwrap();
        assert!(public.get("nextSpotifySync").is_none());
        assert!(serde_json::from_str::<SettingsPatch>(r#"{"nextSpotifySync":123}"#).is_err());
    }
}
