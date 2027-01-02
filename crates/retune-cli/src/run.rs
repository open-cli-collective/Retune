//! Turns one command into a request, and its reply into output.
use crate::{
    args::{Backup, Command, Edit, Import, Lastfm, Merge, Play, Playlist, Settings, Spotify},
    output,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use retune_app::api::{
    self, GetInfoEdit, ImportMatchSelection, RatingChange, Request, Services, TrackRef, UserMessage,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, LazyLock},
};

type Answer = Result<Value, UserMessage>;

fn read<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))
}

/// Runs a single command and stays until what it started is finished.
pub async fn run_to_end(services: &Arc<Services>, command: Command) -> Result<(), UserMessage> {
    let plays = matches!(
        command,
        Command::Play(_) | Command::Toggle { track: Some(_) }
    );
    let imports = matches!(
        command,
        Command::Lastfm(Lastfm::Finish | Lastfm::Sync)
            | Command::Import(
                Import::Start { .. }
                    | Import::Accept { .. }
                    | Import::Retry { .. }
                    | Import::AcceptAll { preview: false },
            )
    );
    let mut answer = run(services, command).await?;
    if plays && answer["started"] == false {
        output::print(&answer);
        return Err("Playback needs Spotify access. Run `spotify connect` or `spotify authorize-playback` first.".into());
    }
    if plays || imports {
        ask(services, Request::WaitUntilIdle {}).await?;
    }
    if imports {
        answer = ask(services, Request::GetImport {}).await?;
    }
    output::print(&answer);
    Ok(())
}

pub async fn run(services: &Arc<Services>, command: Command) -> Answer {
    let output = match &command {
        Command::Artwork { output, .. } => Some(output.clone()),
        _ => None,
    };
    let request = request(command)?;
    let method = request.method();
    let reply = ask(services, request).await?;
    match output {
        Some(output) => save_cover(reply, output.as_deref()),
        None if reply.is_null() && has_no_result(&method) => Ok(json!({ "ok": true })),
        None => Ok(reply),
    }
}

/// Tells an action that is done from a question whose answer is `null`.
fn has_no_result(method: &str) -> bool {
    static SCHEMA: LazyLock<Value> = LazyLock::new(api::schema);
    SCHEMA["methods"][method]["result"]["type"] == "null"
}

async fn ask(services: &Arc<Services>, request: Request) -> Answer {
    let report = |progress| {
        output::report(json!({ "event": "progress", "data": progress }));
    };
    services.request(request, &report).await
}

/// An image is of no use between other text.
fn save_cover(cover: Value, path: Option<&Path>) -> Answer {
    let Some(data) = cover["data"].as_str() else {
        return Ok(cover["url"]
            .as_str()
            .map_or(Value::Null, |url| json!({ "url": url })));
    };
    let bytes = STANDARD.decode(data).map_err(|error| error.to_string())?;
    if let Some(path) = path {
        std::fs::write(path, &bytes).map_err(|error| error.to_string())?;
    }
    Ok(json!({ "mime": cover["mime"], "bytes": bytes.len(), "file": path }))
}

pub fn request(command: Command) -> Result<Request, String> {
    Ok(match command {
        Command::Tracks(filter) => Request::ListTracks {
            sort: filter.sort.into(),
            filter: filter.into(),
        },
        Command::Track { id } => Request::GetTrack { id },
        Command::Values => Request::ListNames {},
        Command::Genres => Request::ListGenres {},
        Command::RateTrack { id, stars } => Request::ClickTrackStar { id, stars },
        Command::RateAlbum {
            artist,
            album,
            stars,
            source,
        } => Request::RateAlbum {
            artist,
            album,
            stars,
            source,
        },
        Command::Enable { ids } => Request::EnableTracks { ids, enabled: true },
        Command::Disable { ids } => Request::EnableTracks {
            ids,
            enabled: false,
        },
        Command::Edit(edit) => edit_request(edit),
        Command::Merge(command) => match command {
            Merge::Preview { ids, target } => Request::PreviewMerge { ids, target },
            Merge::Apply {
                ids,
                target,
                revision,
                edit,
            } => Request::MergeTracks {
                ids,
                target,
                edit: read(&edit)?,
                revision,
            },
            Merge::Undo { id } => Request::UndoMerge { id },
        },
        Command::Remove { ids } => Request::RemoveTracks { ids },
        Command::Removed => Request::ListRemovedTracks {},
        Command::Restore { uri } => Request::RestoreTrack { uri },
        Command::AddFiles { paths } => Request::AddFiles { paths },
        Command::Artwork { uri, width, .. } => Request::GetArtwork { uri, width },
        Command::Play(play) => match play {
            Play::Library { filter, start } => Request::PlayLibrary {
                sort: filter.sort.into(),
                filter: filter.into(),
                start,
            },
            Play::Playlist { id, sort, start } => Request::PlayPlaylist {
                id,
                sort: sort.into(),
                start,
            },
            Play::Tracks { tracks, start } => Request::PlayTracks {
                tracks: track_refs(tracks),
                start,
            },
        },
        Command::Toggle { track: None } => Request::TogglePlayback {},
        Command::Toggle { track: Some(track) } => Request::ToggleTrack {
            track: track_ref(track),
        },
        Command::Status => Request::GetPlayer {},
        Command::Wait => Request::WaitUntilIdle {},
        Command::Pause => Request::Pause {},
        Command::Resume => Request::Resume {},
        Command::Stop => Request::Stop {},
        Command::Next => Request::Next {},
        Command::Previous => Request::Previous {},
        Command::Queue => Request::GetQueue {},
        Command::Enqueue { tracks } => Request::AddToQueue {
            tracks: track_refs(tracks),
        },
        Command::Jump { position } => Request::PlayQueued {
            position,
            revision: None,
        },
        Command::Seek { seconds } => Request::Seek { seconds },
        Command::Volume { percent } => Request::SetVolume { percent },
        Command::Repeat { mode } => Request::SetRepeat { mode },
        Command::Shuffle { on } => Request::SetShuffle { on },
        Command::PendingPlay { cancel: false } => Request::GetPendingPlay {},
        Command::PendingPlay { cancel: true } => Request::CancelPendingPlay {},
        Command::Spotify(command) => spotify(command)?,
        Command::Playlist(command) => playlist(command),
        Command::Settings(command) => match command {
            Settings::Show => Request::GetSettings {},
            Settings::Set { json } => Request::UpdateSettings {
                patch: read(&json)?,
            },
            Settings::CacheUsage => Request::GetAudioCache {},
            Settings::ClearCache {
                only_other_qualities,
            } => Request::ClearAudioCache {
                only_other_qualities,
            },
        },
        Command::Backup(command) => match command {
            Backup::Export { file } => Request::ExportBackup { file },
            Backup::Merge { file } => Request::ImportBackup {
                file,
                replace: false,
            },
            // The argument parser insists on `--yes`.
            Backup::Replace { file, yes: _ } => Request::ImportBackup {
                file,
                replace: true,
            },
        },
        Command::Lastfm(command) => match command {
            Lastfm::State => Request::GetLastfm {},
            Lastfm::Connect => Request::ConnectLastfm {},
            Lastfm::Finish => Request::FinishLastfm {},
            Lastfm::Disconnect => Request::DisconnectLastfm {},
            Lastfm::Sync => Request::SyncPlays {},
            Lastfm::SyncStatus => Request::GetPlaySync {},
        },
        Command::Import(command) => import(command)?,
    })
}

fn track_refs(tracks: Vec<String>) -> Vec<TrackRef> {
    tracks.into_iter().map(track_ref).collect()
}

fn track_ref(text: String) -> TrackRef {
    match text.parse() {
        Ok(id) => TrackRef::Id(id),
        Err(_) => TrackRef::Uri(text),
    }
}

fn edit_request(edit: Edit) -> Request {
    let rated = edit.clear_rating || edit.rating.is_some();
    Request::EditTracks {
        ids: edit.ids,
        edit: GetInfoEdit {
            name: edit.name,
            art: edit.artist,
            alb: edit.album,
            cat: edit.genre,
            rating_change: rated.then_some(RatingChange { stars: edit.rating }),
        },
    }
}

fn spotify(command: Spotify) -> Result<Request, String> {
    Ok(match command {
        Spotify::Route { json } => Request::ResolveSpotifyRoute {
            route: read(&json)?,
        },
        Spotify::State => Request::GetConnection {},
        Spotify::Connect => Request::ConnectSpotify {},
        Spotify::AuthorizePlayback => Request::AllowSpotifyPlayback {},
        Spotify::Disconnect => Request::DisconnectSpotify {},
        Spotify::Sync => Request::SyncSpotify {},
        Spotify::SyncStatus => Request::GetSyncStatus {},
        Spotify::Search { query, offset } => Request::SearchSpotify { query, offset },
        Spotify::Album { uri } => Request::GetSpotifyAlbum { uri },
        Spotify::Artist { id } => Request::GetSpotifyArtist { id },
        Spotify::ArtistAlbums { id, offset } => Request::GetSpotifyArtistAlbums { id, offset },
        Spotify::Followed => Request::ListFollowedArtists {},
        Spotify::Following { id } => Request::GetFollowing { id },
        Spotify::Follow { id } => Request::FollowArtist { id, follow: true },
        Spotify::Unfollow { id } => Request::FollowArtist { id, follow: false },
        Spotify::SaveAlbum { uri, name, artist } => Request::SaveSpotifyAlbum { uri, name, artist },
        Spotify::UnsaveAlbum { uri } => Request::UnsaveSpotifyAlbum { uri },
        Spotify::SaveTracks { uris } => Request::SaveSpotifyTracks { uris },
        Spotify::UnsaveTrack { uri } => Request::UnsaveSpotifyTrack { uri },
        Spotify::Destination { uri, to } => Request::FindTrackPage { uri, to },
    })
}

fn playlist(command: Playlist) -> Request {
    match command {
        Playlist::List { uris } => Request::ListPlaylists { uris },
        Playlist::Open { id, sort } => Request::OpenPlaylist {
            id,
            sort: sort.into(),
        },
        Playlist::Tracks { id, sort } => Request::ListPlaylistTracks {
            id,
            sort: sort.into(),
        },
        Playlist::Create { name } => Request::CreatePlaylist { name },
        Playlist::Delete { id } => Request::DeletePlaylist { id },
        Playlist::Add { id, uris } => Request::AddToPlaylist { id, uris },
        Playlist::AddAlbum { id, album, label } => Request::AddAlbumToPlaylist { id, album, label },
        Playlist::Move {
            id,
            from,
            before,
            count,
        } => Request::MoveInPlaylist {
            generation: None,
            id,
            from,
            before,
            count,
        },
        Playlist::Remove { id, positions } => Request::RemoveFromPlaylist {
            id,
            positions,
            generation: None,
        },
        Playlist::Order { ids } => Request::OrderPlaylists { ids },
        Playlist::ShadowCandidates => Request::ListShadowCandidates {},
        Playlist::Shadow { id, account } => Request::ShadowPlaylist { id, account },
        Playlist::StopShadowing { id } => Request::StopShadowing { id },
        Playlist::RefreshShadows { id, force } => Request::RefreshShadows { id, force },
    }
}

fn import(command: Import) -> Result<Request, String> {
    Ok(match command {
        Import::Start { defaults } => Request::StartImport {
            defaults: defaults.as_deref().map(read).transpose()?,
        },
        Import::State => Request::GetImport {},
        Import::Queue { cursor, limit } => Request::ListImportBatches {
            cursor,
            limit: limit as usize,
        },
        Import::KeepOpen { open } => Request::SetImporterOpen { open },
        Import::QueueView { request } => Request::SearchImportBatches {
            request: read(&request)?,
        },
        Import::Page { batch, prepare } => Request::GetImportBatch {
            batch: batch.into(),
            prepare_only: prepare,
            edits: None,
        },
        Import::Combine { batches } => Request::CombineImportBatches { batches },
        Import::Rename { batch, name } => Request::RenameImportBatch {
            batch: batch.into(),
            name,
        },
        Import::Review {
            batch,
            action,
            view: Some(json),
        } => Request::CommitImportReview {
            batch: batch.into(),
            action,
            view: read(&json)?,
        },
        Import::Review {
            batch,
            action,
            view: None,
        } => Request::ReviewImportBatch {
            batch: batch.into(),
            action,
        },
        Import::Options { batch, json } => Request::SetImportOptions {
            batch: batch.into(),
            options: read(&json)?,
        },
        Import::CountMode { uri, mode } => Request::SetImportCountMode { uri, mode },
        Import::SearchTerms { show } => Request::ShowImportSearchTerms { show },
        Import::Select { batch, matches } => Request::SelectImportMatches {
            batch,
            matches: matches
                .into_iter()
                .map(|(id, uri)| ImportMatchSelection { id, uri })
                .collect(),
        },
        Import::SearchAlbums {
            batch,
            artist,
            query,
        } => Request::SearchImportAlbums {
            batch,
            artist,
            query,
        },
        Import::PreviewAlbum(album) => Request::PreviewImportAlbum {
            batch: album.batch,
            artist: album.artist,
            uri: album.uri,
        },
        Import::AddAlbum(album) => Request::AddImportAlbum {
            batch: album.batch,
            artist: album.artist,
            uri: album.uri,
        },
        Import::RemoveAlbum(album) => Request::RemoveImportAlbum {
            batch: album.batch,
            artist: album.artist,
            uri: album.uri,
        },
        Import::IncludeAlbum { album, include } => Request::IncludeImportAlbum {
            batch: album.batch,
            artist: album.artist,
            uri: album.uri,
            include,
        },
        Import::MatchSeveral(batch) => Request::MatchSeveralAlbums {
            batch: batch.into(),
        },
        Import::ChangeTrack { batch, row, query } => {
            Request::ChangeImportTrack { batch, row, query }
        }
        Import::ChangeAlbum { batch, row, query } => {
            Request::ChangeImportAlbum { batch, row, query }
        }
        Import::Accept {
            batch,
            row,
            archive_rest,
            options,
        } => Request::AcceptImport {
            batch: batch.into(),
            rows: (!row.is_empty()).then_some(row),
            archive_rest,
            options: options.as_deref().map(read).transpose()?,
            next: None,
        },
        Import::Retry { batch } => Request::RetryImport { batch },
        Import::AcceptAll { preview: true } => Request::PreviewAcceptAll {},
        Import::AcceptAll { preview: false } => Request::AcceptAllImports {},
    })
}
