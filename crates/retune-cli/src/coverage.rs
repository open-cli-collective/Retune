//! Every command the desktop windows can call must be possible here, unless
//! it only makes sense with a window.
use crate::args::Cli;
use clap::{CommandFactory, Parser};
use std::collections::BTreeMap;

const DESKTOP: &str = include_str!("../../../apps/desktop/src-tauri/src/lib.rs");

/// Why a desktop command has no counterpart.
const WINDOW_ONLY: &[(&str, &str)] = &[
    (
        "set_library_display_order",
        "remembers how a window sorted rows",
    ),
    ("subscribe_main_events", "events are printed"),
    ("unsubscribe_main_events", "events are printed"),
    ("open_preferences", "opens a window"),
    ("get_appearance", "colours a window"),
    ("open_lastfm_importer", "opens a window"),
    (
        "preload_player_step",
        "hides loading behind a hovered button",
    ),
    (
        "preload_library_track",
        "hides loading behind a hovered row",
    ),
    (
        "preload_playlist_track",
        "hides loading behind a hovered row",
    ),
    (
        "lastfm_import_play_track",
        "one window asks another to play",
    ),
    (
        "lastfm_import_playback",
        "one window shows another's player",
    ),
    ("open_spotify_playlist", "opens a link"),
    ("open_external_destination", "opens a link"),
    ("load_diagnostics", "reads the desktop's log file"),
    ("email_diagnostics", "opens an email draft"),
];

const EQUIVALENT: &[(&str, &str)] = &[
    ("browse", "tracks words --artist A"),
    ("metadata_values", "values"),
    ("genre_values", "genres"),
    ("click_track_star", "rate-track 1 5"),
    ("set_track_enabled", "disable 1"),
    ("set_album_rating", "rate-album A B 4"),
    ("get_track", "track 1"),
    ("get_track_merge", "merge preview 1 2"),
    (
        "merge_library_tracks",
        "merge apply 1 2 --target u --revision r --edit {}",
    ),
    ("undo_track_merge", "merge undo 1"),
    ("remove_retune_tracks", "remove 1"),
    ("removed_retune_tracks", "removed"),
    ("restore_retune_track", "restore u"),
    ("edit_track", "edit 1 --name N"),
    ("set_track_infos", "edit 1 2 --genre G"),
    ("get_settings", "settings show"),
    ("audio_cache_usage", "settings cache-usage"),
    ("clear_audio_cache", "settings clear-cache"),
    ("update_settings", "settings set {}"),
    ("connection_state", "spotify state"),
    ("connect_spotify", "spotify connect"),
    ("authorize_spotify_playback", "spotify authorize-playback"),
    ("disconnect_spotify", "spotify disconnect"),
    ("sync_from_spotify", "spotify sync"),
    ("spotify_sync_status", "spotify sync-status"),
    ("spotify_search", "spotify search words"),
    ("spotify_album_page", "spotify album u"),
    ("spotify_artist_page", "spotify artist a"),
    ("spotify_artist_following", "spotify following a"),
    ("spotify_follow_artist", "spotify follow a"),
    ("spotify_artist_albums", "spotify artist-albums a"),
    ("add_spotify_album", "spotify save-album u N A"),
    ("remove_spotify_album", "spotify unsave-album u"),
    ("add_spotify_track", "spotify save-tracks u"),
    ("add_spotify_tracks", "spotify save-tracks u v"),
    ("remove_spotify_track", "spotify unsave-track u"),
    ("playlists_list", "playlist list"),
    ("discover_shadow_playlists", "playlist shadow-candidates"),
    ("shadow_playlist", "playlist shadow p"),
    ("stop_shadowing_playlist", "playlist stop-shadowing p"),
    ("refresh_shadow_playlists", "playlist refresh-shadows"),
    (
        "resolve_spotify_track_destination",
        "spotify destination u album",
    ),
    ("reorder_playlists", "playlist order p q"),
    ("playlist_unfollow", "playlist delete p"),
    ("playlist_create", "playlist create N"),
    ("playlist_tracks", "playlist tracks p"),
    ("playlist_add", "playlist add p u"),
    ("playlist_add_album", "playlist add-album p u"),
    ("playlist_reorder", "playlist move p 3 0"),
    ("playlist_remove", "playlist remove p 0"),
    ("play_tracks", "play library"),
    ("pending_playback", "pending-play --cancel"),
    ("player_toggle", "toggle"),
    ("player_next", "next"),
    ("player_prev", "previous"),
    ("player_seek", "seek 10"),
    ("player_set_volume", "volume 50"),
    ("set_repeat", "repeat all"),
    ("set_shuffle", "shuffle true"),
    ("track_artwork", "artwork u"),
    ("lastfm_state", "lastfm state"),
    ("connect_lastfm", "lastfm connect"),
    ("finish_lastfm", "lastfm finish"),
    ("disconnect_lastfm", "lastfm disconnect"),
    ("lastfm_import_state", "import state"),
    ("lastfm_import_queue", "import queue"),
    ("lastfm_import_page", "import page 1 A B"),
    ("lastfm_import_combine_batches", "import combine 1 2"),
    ("lastfm_import_rename_batch", "import rename 1 A B N"),
    ("start_lastfm_import", "import start"),
    ("sync_lastfm_plays", "lastfm sync"),
    ("lastfm_sync_status", "lastfm sync-status"),
    ("lastfm_import_review", "import review 1 A B skip-album"),
    ("lastfm_import_options", "import options 1 A B {}"),
    ("lastfm_import_count_mode", "import count-mode u overwrite"),
    ("lastfm_import_search_terms", "import search-terms true"),
    ("lastfm_import_select_match", "import select 1 row=u"),
    (
        "lastfm_import_select_matches",
        "import select 1 row=u other=v",
    ),
    (
        "lastfm_import_collection_search_albums",
        "import search-albums 1 A words",
    ),
    (
        "lastfm_import_collection_preview_album",
        "import preview-album 1 A u",
    ),
    (
        "lastfm_import_collection_add_album",
        "import add-album 1 A u",
    ),
    (
        "lastfm_import_collection_remove_album",
        "import remove-album 1 A u",
    ),
    (
        "lastfm_import_collection_set_album_import",
        "import include-album 1 A u false",
    ),
    (
        "lastfm_import_activate_collection",
        "import match-several 1 A B",
    ),
    (
        "lastfm_import_change_track",
        "import change-track 1 row words",
    ),
    (
        "lastfm_import_change_album",
        "import change-album 1 row words",
    ),
    ("lastfm_import_apply", "import accept 1 A B"),
    ("lastfm_import_retry_apply", "import retry 1"),
    (
        "lastfm_import_prepare_accept_all",
        "import accept-all --preview",
    ),
    ("lastfm_import_accept_all", "import accept-all"),
];

/// Menu items call `Services` without a window command.
const MENU: &[&str] = &[
    "add-files music",
    "backup export b.json",
    "backup merge b.json",
    "backup replace b.json --yes",
];

fn parse(line: &str) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(
        ["retune-cli", "--data-dir", "d"]
            .into_iter()
            .chain(line.split(' ')),
    )
}

#[test]
fn every_desktop_command_has_a_counterpart_or_needs_a_window() {
    let list = DESKTOP.split_once("generate_handler![").unwrap().1;
    let mut known = BTreeMap::new();
    for (name, value) in WINDOW_ONLY.iter().chain(EQUIVALENT) {
        assert!(known.insert(*name, *value).is_none(), "{name} twice");
    }
    for path in list.split_once(']').unwrap().0.split(',') {
        let name = path.trim().rsplit("::").next().unwrap();
        assert!(
            known.remove(name).is_some(),
            "{name} has no command here. Add one, or say why it needs a window."
        );
    }
    assert!(known.is_empty(), "no longer on the desktop: {known:?}");
}

#[test]
fn counterparts_are_real_commands() {
    Cli::command().debug_assert();
    for line in EQUIVALENT.iter().map(|(_, line)| line).chain(MENU) {
        if let Err(error) = parse(line) {
            panic!("{line}: {error}");
        }
    }
    assert!(parse("backup replace b.json").is_err(), "needs --yes");
}
