//! Whatever a window can do, other frontends must be able to do too.
use retune_app::api::method_names;
use std::collections::BTreeMap;

const COMMANDS: &str = include_str!("lib.rs");

/// Why a command is not in the API.
const WINDOW_ONLY: &[(&str, &str)] = &[
    ("subscribe_main_events", "subscribes to events"),
    ("unsubscribe_main_events", "subscribes to events"),
    (
        "set_main_progress_visible",
        "controls progress delivery to the main window",
    ),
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

/// The request that does the same. Windows use the typed methods, which also
/// save them from reading what they already have.
const REQUESTS: &[(&str, &str)] = &[
    ("browse", "listTracks"),
    ("metadata_values", "listNames"),
    ("genre_values", "listGenres"),
    ("click_track_star", "clickTrackStar"),
    ("set_track_enabled", "enableTracks"),
    ("set_album_rating", "rateAlbum"),
    ("get_track", "getTrack"),
    ("get_track_merge", "previewMerge"),
    ("merge_library_tracks", "mergeTracks"),
    ("undo_track_merge", "undoMerge"),
    ("remove_retune_tracks", "removeTracks"),
    ("removed_retune_tracks", "listRemovedTracks"),
    ("restore_retune_track", "restoreTrack"),
    ("edit_track", "editTracks"),
    ("set_track_infos", "editTracks"),
    ("get_settings", "getSettings"),
    ("audio_cache_usage", "getAudioCache"),
    ("clear_audio_cache", "clearAudioCache"),
    ("update_settings", "updateSettings"),
    ("connection_state", "getConnection"),
    ("connect_spotify", "connectSpotify"),
    ("start_spotify_sign_in", "connectSpotify"),
    ("authorize_spotify_playback", "allowSpotifyPlayback"),
    ("disconnect_spotify", "disconnectSpotify"),
    ("sync_from_spotify", "syncSpotify"),
    ("spotify_sync_status", "getSyncStatus"),
    ("resolve_spotify_route", "resolveSpotifyRoute"),
    ("spotify_search", "searchSpotify"),
    ("spotify_album_page", "getSpotifyAlbum"),
    ("spotify_artist_page", "getSpotifyArtist"),
    ("spotify_artist_following", "getFollowing"),
    ("spotify_follow_artist", "followArtist"),
    ("spotify_artist_albums", "getSpotifyArtistAlbums"),
    ("add_spotify_album", "saveSpotifyAlbum"),
    ("remove_spotify_album", "unsaveSpotifyAlbum"),
    ("add_spotify_track", "saveSpotifyTracks"),
    ("add_spotify_tracks", "saveSpotifyTracks"),
    ("remove_spotify_track", "unsaveSpotifyTrack"),
    ("playlists_list", "listPlaylists"),
    ("discover_shadow_playlists", "listShadowCandidates"),
    ("shadow_playlist", "shadowPlaylist"),
    ("stop_shadowing_playlist", "stopShadowing"),
    ("refresh_shadow_playlists", "refreshShadows"),
    ("resolve_spotify_track_destination", "findTrackPage"),
    ("reorder_playlists", "orderPlaylists"),
    ("playlist_unfollow", "deletePlaylist"),
    ("playlist_create", "createPlaylist"),
    ("playlist_tracks", "listPlaylistTracks"),
    ("playlist_order", "listPlaylistTracks"),
    ("playlist_add", "addToPlaylist"),
    ("playlist_add_album", "addAlbumToPlaylist"),
    ("playlist_reorder", "moveInPlaylist"),
    ("playlist_remove", "removeFromPlaylist"),
    ("play_tracks", "playLibrary"),
    ("pending_playback", "getPendingPlay"),
    ("player_toggle", "togglePlayback"),
    ("player_next", "next"),
    ("player_prev", "previous"),
    ("player_seek", "seek"),
    ("player_set_volume", "setVolume"),
    ("set_repeat", "setRepeat"),
    ("set_shuffle", "setShuffle"),
    ("track_artwork", "getArtwork"),
    ("lastfm_state", "getLastfm"),
    ("connect_lastfm", "connectLastfm"),
    ("finish_lastfm", "finishLastfm"),
    ("disconnect_lastfm", "disconnectLastfm"),
    ("lastfm_import_state", "getImport"),
    ("lastfm_import_queue", "searchImportBatches"),
    ("lastfm_import_page", "getImportBatch"),
    ("lastfm_import_combine_batches", "combineImportBatches"),
    ("lastfm_import_rename_batch", "renameImportBatch"),
    ("start_lastfm_import", "startImport"),
    ("sync_lastfm_plays", "syncPlays"),
    ("lastfm_sync_status", "getPlaySync"),
    ("lastfm_import_review", "reviewImportBatch"),
    ("lastfm_import_options", "setImportOptions"),
    ("lastfm_import_count_mode", "setImportCountMode"),
    ("lastfm_import_search_terms", "showImportSearchTerms"),
    ("lastfm_import_select_match", "selectImportMatches"),
    ("lastfm_import_select_matches", "selectImportMatches"),
    (
        "lastfm_import_collection_search_albums",
        "searchImportAlbums",
    ),
    (
        "lastfm_import_collection_preview_album",
        "previewImportAlbum",
    ),
    ("lastfm_import_collection_add_album", "addImportAlbum"),
    ("lastfm_import_collection_remove_album", "removeImportAlbum"),
    (
        "lastfm_import_collection_set_album_import",
        "includeImportAlbum",
    ),
    ("lastfm_import_activate_collection", "matchSeveralAlbums"),
    ("lastfm_import_change_track", "changeImportTrack"),
    ("lastfm_import_change_album", "changeImportAlbum"),
    ("lastfm_import_apply", "acceptImport"),
    ("lastfm_import_retry_apply", "retryImport"),
    ("lastfm_import_prepare_accept_all", "previewAcceptAll"),
    ("lastfm_import_accept_all", "acceptAllImports"),
];

#[test]
fn every_command_is_in_the_api_or_needs_a_window() {
    let list = COMMANDS.split_once("generate_handler![").unwrap().1;
    let mut known = BTreeMap::new();
    for (name, value) in WINDOW_ONLY.iter().chain(REQUESTS) {
        assert!(known.insert(*name, *value).is_none(), "{name} twice");
    }
    for path in list.split_once(']').unwrap().0.split(',') {
        let name = path.trim().rsplit("::").next().unwrap();
        assert!(
            known.remove(name).is_some(),
            "{name} is not in the API. Add a request, or say why it needs a window."
        );
    }
    assert!(known.is_empty(), "no longer a command: {known:?}");
    for (_, request) in REQUESTS {
        assert!(
            method_names().iter().any(|name| name == request),
            "{request}"
        );
    }
}
