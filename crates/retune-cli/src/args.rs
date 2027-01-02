//! The command line. Every request of the API has a command here;
//! `coverage.rs` checks that.
use clap::{Args, Parser, Subcommand};
use retune_app::api::{
    CountMode, RepeatMode, ReviewAction, ReviewBatchKey, SortColumn, SourceId, SpotifyDestination,
    TrackFilter,
};
use serde::de::DeserializeOwned;
use std::path::PathBuf;

/// Retune without a window.
///
/// Results are printed as JSON. What happens meanwhile is printed to the error
/// output, one JSON object per line. Without a command, Retune reads commands
/// from the input until it ends. Programs should use `serve` instead.
#[derive(Parser)]
#[command(name = "retune", version)]
pub struct Cli {
    /// The folder with the library, settings and accounts. Created if missing.
    /// Every command but `schema` needs one.
    #[arg(long, env = "RETUNE_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub action: Option<Action>,
}

#[derive(Subcommand)]
pub enum Action {
    #[command(flatten)]
    Command(Box<Command>),
    /// Let another program use Retune: requests on the input, and replies and
    /// events on the output, as JSON-RPC 2.0, one per line. Ends with the input.
    Serve,
    /// Describe everything `serve` understands and sends, as JSON Schema.
    Schema,
}

/// One line of input.
#[derive(Parser)]
#[command(multicall = true)]
pub struct Line {
    #[command(subcommand)]
    pub action: LineAction,
}

#[derive(Subcommand)]
pub enum LineAction {
    #[command(flatten)]
    Command(Box<Command>),
    /// Save and exit.
    Quit,
}

#[derive(Subcommand)]
pub enum Command {
    /// List tracks, with the genres, artists and albums to narrow them by.
    Tracks(Filter),
    /// Show everything known about a track.
    Track {
        id: u64,
    },
    /// List the names already in use, for completion.
    Values,
    /// List genres.
    Genres,
    /// Click a star of a track. The current rating's star clears it.
    RateTrack {
        id: u64,
        stars: u8,
    },
    /// Rate an album, or clear its rating.
    RateAlbum {
        artist: String,
        album: String,
        stars: Option<u8>,
        #[arg(long, default_value = "music", value_parser = word::<SourceId>)]
        source: SourceId,
    },
    /// Let tracks play again.
    Enable {
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Skip tracks during playback.
    Disable {
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// Change the names or rating of tracks. Files are not modified.
    Edit(Edit),
    /// Combine duplicates.
    #[command(subcommand)]
    Merge(Merge),
    /// Remove tracks from Retune only, not from Spotify or the disk.
    Remove {
        #[arg(required = true)]
        ids: Vec<u64>,
    },
    /// List removed tracks.
    Removed,
    /// Bring back a removed track.
    Restore {
        uri: String,
    },
    /// Add audio files and folders.
    AddFiles {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Find a track's cover. Prints a link, or saves the image of a local file.
    Artwork {
        uri: String,
        #[arg(long, default_value_t = 300)]
        width: u32,
        /// Where to save a local file's image.
        #[arg(long)]
        output: Option<PathBuf>,
    },

    /// Start playing. As a single command, waits until playback stops.
    #[command(subcommand)]
    Play(Play),
    /// Pause if playing, otherwise resume.
    Toggle {
        /// Do so only if this is the current track, otherwise play it.
        track: Option<String>,
    },
    /// Show what is playing. While playing, the position can be a second
    /// behind.
    Status,
    /// Wait until playback stops and importer work is done. Paused playback
    /// has not stopped.
    Wait,
    Pause,
    Resume,
    /// Stop at the current track. `resume` starts it again.
    Stop,
    Next,
    Previous,
    /// List what is playing, in the order it plays.
    Queue,
    /// Add tracks to the end of the queue, by library ID or address.
    Enqueue {
        #[arg(required = true)]
        tracks: Vec<String>,
    },
    /// Play the track at a position of the queue, from 0.
    Jump {
        position: usize,
    },
    /// Go to a position in the current track.
    Seek {
        seconds: u64,
    },
    /// Set the volume, 0 to 100.
    Volume {
        #[arg(value_parser = clap::value_parser!(u8).range(0..=100))]
        percent: u8,
    },
    /// off, all or one.
    Repeat {
        #[arg(value_parser = word::<RepeatMode>)]
        mode: RepeatMode,
    },
    Shuffle {
        #[arg(action = clap::ArgAction::Set)]
        on: bool,
    },
    /// Show or cancel a play request that waits for Spotify access.
    PendingPlay {
        #[arg(long)]
        cancel: bool,
    },

    /// The Spotify account, catalog and saved music.
    #[command(subcommand)]
    Spotify(Spotify),
    /// Playlists, and copies of other people's playlists.
    #[command(subcommand)]
    Playlist(Playlist),
    /// Preferences.
    #[command(subcommand)]
    Settings(Settings),
    /// Library backups.
    #[command(subcommand)]
    Backup(Backup),
    /// The Last.fm account and new plays.
    #[command(subcommand)]
    Lastfm(Lastfm),
    /// The Last.fm history importer.
    #[command(subcommand)]
    Import(Import),
}

/// A value the services already know how to read, such as `off` or `music`.
fn word<T: DeserializeOwned>(value: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(value.into()))
        .map_err(|error| error.to_string())
}

#[derive(Args)]
pub struct Filter {
    /// Words to find.
    pub query: Option<String>,
    #[arg(long, default_value = "music", value_parser = word::<SourceId>)]
    pub source: SourceId,
    #[arg(long)]
    pub genre: Vec<String>,
    #[arg(long)]
    pub artist: Vec<String>,
    #[arg(long)]
    pub album: Vec<String>,
    /// Only tracks that were played.
    #[arg(long, conflicts_with = "never_played")]
    pub played: bool,
    #[arg(long)]
    pub never_played: bool,
    /// Only tracks with a rating, their own or their album's.
    #[arg(long, conflicts_with = "not_rated")]
    pub rated: bool,
    #[arg(long)]
    pub not_rated: bool,
    #[command(flatten)]
    pub sort: Sort,
}

/// How to order tracks. Leading "The" counts unless the settings ignore it.
#[derive(Args, Clone, Copy, Default)]
pub struct Sort {
    /// A column, such as `name`, `artist`, `plays`, `lastPlayed` or
    /// `releaseDate`.
    #[arg(long, value_parser = word::<SortColumn>)]
    pub sort: Option<SortColumn>,
    /// Highest or last first.
    #[arg(long, requires = "sort")]
    pub desc: bool,
}

fn either(yes: bool, no: bool) -> Option<bool> {
    (yes || no).then_some(yes)
}

impl From<Filter> for TrackFilter {
    fn from(filter: Filter) -> Self {
        Self {
            source: filter.source,
            query: filter.query,
            genres: filter.genre,
            artists: filter.artist,
            albums: filter.album,
            played: either(filter.played, filter.never_played),
            rated: either(filter.rated, filter.not_rated),
        }
    }
}

impl From<Sort> for retune_app::api::Sort {
    fn from(sort: Sort) -> Self {
        Self {
            column: sort.sort,
            desc: sort.desc,
        }
    }
}

#[derive(Args)]
pub struct Edit {
    #[arg(required = true)]
    pub ids: Vec<u64>,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub artist: Option<String>,
    #[arg(long)]
    pub album: Option<String>,
    #[arg(long)]
    pub genre: Option<String>,
    #[arg(long, conflicts_with = "clear_rating")]
    pub rating: Option<u8>,
    #[arg(long)]
    pub clear_rating: bool,
}

#[derive(Subcommand)]
pub enum Merge {
    /// Show what would be combined, and the revision `apply` needs.
    Preview {
        #[arg(required = true)]
        ids: Vec<u64>,
        /// Keep this track instead of one of the others.
        #[arg(long)]
        target: Option<String>,
    },
    Apply {
        #[arg(required = true)]
        ids: Vec<u64>,
        #[arg(long)]
        target: String,
        #[arg(long)]
        revision: String,
        /// JSON with name, artist, album, genre, rating and playCount.
        #[arg(long)]
        edit: String,
    },
    Undo {
        id: u64,
    },
}

#[derive(Subcommand)]
pub enum Play {
    /// The library tracks that `tracks` lists for the same arguments.
    Library {
        #[command(flatten)]
        filter: Filter,
        /// Position to start at, from 0. Otherwise shuffle may choose.
        #[arg(long)]
        start: Option<usize>,
    },
    Playlist {
        id: String,
        #[command(flatten)]
        sort: Sort,
        /// Position in the sorted list to start at, from 0.
        #[arg(long)]
        start: Option<usize>,
    },
    /// Library IDs, or addresses such as `spotify:track:...`.
    Tracks {
        #[arg(required = true)]
        tracks: Vec<String>,
        #[arg(long)]
        start: Option<usize>,
    },
}

#[derive(Subcommand)]
pub enum Spotify {
    /// Show whether the account is connected.
    State,
    /// Print the page to approve, wait for approval in a browser on this
    /// computer, and read the library. A second page may ask to allow playback.
    Connect,
    /// Allow playback on this computer, if that was skipped in `connect`.
    AuthorizePlayback,
    Disconnect,
    /// Read saved music and playlists from Spotify.
    Sync,
    SyncStatus,
    Search {
        query: String,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    Album {
        uri: String,
    },
    Artist {
        id: String,
    },
    ArtistAlbums {
        id: String,
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// List the artists you follow.
    Followed,
    /// Show whether you follow an artist.
    Following {
        id: String,
    },
    Follow {
        id: String,
    },
    Unfollow {
        id: String,
    },
    SaveAlbum {
        uri: String,
        name: String,
        artist: String,
    },
    UnsaveAlbum {
        uri: String,
    },
    SaveTracks {
        #[arg(required = true)]
        uris: Vec<String>,
    },
    UnsaveTrack {
        uri: String,
    },
    /// Resolve a Spotify route from a JSON query, navigation array and action.
    Route {
        json: String,
    },
    /// Find a track's album or artist.
    Destination {
        uri: String,
        #[arg(value_parser = word::<SpotifyDestination>)]
        to: SpotifyDestination,
    },
}

#[derive(Subcommand)]
pub enum Playlist {
    /// List playlists, and whether each contains all the given tracks.
    List {
        uris: Vec<String>,
    },
    /// Show rows and their session-local generation. Use serve for guarded edits.
    Open {
        id: String,
        #[command(flatten)]
        sort: Sort,
    },
    /// List a playlist's tracks. `position` is the place to use in `move` and
    /// `remove`, however the list is sorted.
    Tracks {
        id: String,
        #[command(flatten)]
        sort: Sort,
    },
    Create {
        name: String,
    },
    /// Delete your playlist, or stop following someone else's.
    Delete {
        id: String,
    },
    Add {
        id: String,
        #[arg(required = true)]
        uris: Vec<String>,
    },
    AddAlbum {
        id: String,
        album: String,
        #[arg(long)]
        label: Option<String>,
    },
    /// Move tracks in front of another position. Positions start at 0.
    Move {
        id: String,
        from: u32,
        before: u32,
        #[arg(long, default_value_t = 1)]
        count: u32,
    },
    /// Remove tracks by position, from 0.
    Remove {
        id: String,
        #[arg(required = true)]
        positions: Vec<u32>,
    },
    /// Set the order of the playlist list.
    Order {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// List other people's playlists that can be copied.
    ShadowCandidates,
    /// Keep a copy of someone else's playlist.
    Shadow {
        id: String,
        #[arg(long)]
        account: Option<String>,
    },
    StopShadowing {
        id: String,
    },
    /// Update one copy, or all of them.
    RefreshShadows {
        id: Option<String>,
        /// Also update recent copies.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
pub enum Settings {
    Show,
    /// Change settings, for example '{"spotifyClientId":"..."}'.
    Set {
        json: String,
    },
    /// Show how much cached Spotify audio is on disk.
    CacheUsage,
    ClearCache {
        /// Keep audio of the current streaming quality.
        #[arg(long)]
        only_other_qualities: bool,
    },
}

#[derive(Subcommand)]
pub enum Backup {
    Export {
        file: PathBuf,
    },
    /// Add a backup to the library.
    Merge {
        file: PathBuf,
    },
    /// Replace the library with a backup. This cannot be undone.
    Replace {
        file: PathBuf,
        /// Confirm that the current library is replaced.
        #[arg(long, required = true)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum Lastfm {
    State,
    /// Print the page to approve. Run `finish` after approving.
    Connect,
    Finish,
    Disconnect,
    /// Read plays recorded since the last sync.
    Sync,
    SyncStatus,
}

#[derive(Args)]
pub struct Batch {
    pub batch: u32,
    pub artist: String,
    pub album: String,
}

impl From<Batch> for ReviewBatchKey {
    fn from(batch: Batch) -> Self {
        Self {
            batch_id: batch.batch,
            artist: batch.artist,
            album: batch.album,
        }
    }
}

/// An album offered as a match for one batch.
#[derive(Args)]
pub struct AlbumMatch {
    pub batch: u32,
    pub artist: String,
    pub uri: String,
}

#[derive(Subcommand)]
pub enum Import {
    /// Download the full history, or continue. As a single command, waits
    /// until the download stops.
    Start {
        /// JSON with importContent, includeHistoricalPlayCounts and wholeAlbum.
        #[arg(long)]
        defaults: Option<String>,
    },
    State,
    /// List batches to review.
    Queue {
        #[arg(long, default_value_t = 0)]
        cursor: usize,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Keep the importer in memory between commands, or stop that. Only of use
    /// when `retune` reads several commands from its input.
    KeepOpen {
        #[arg(action = clap::ArgAction::Set)]
        open: bool,
    },
    /// Search and sort the batches. Takes the same JSON request as a window's
    /// list, for example '{"kind":"open","sort":"plays","query":"","archived":false}'.
    QueueView {
        request: String,
    },
    /// Show a batch and its matches.
    Page {
        #[command(flatten)]
        batch: Batch,
        /// Only find matches, for later.
        #[arg(long)]
        prepare: bool,
    },
    Combine {
        #[arg(required = true, num_args = 2..)]
        batches: Vec<u32>,
    },
    Rename {
        #[command(flatten)]
        batch: Batch,
        name: String,
    },
    /// archive-batch, unarchive-batch, skip-album, ignore-album, ignore-artist
    /// or restore.
    Review {
        #[command(flatten)]
        batch: Batch,
        #[arg(value_parser = word::<ReviewAction>)]
        action: ReviewAction,
        /// Reopen the queue after saving. Pass an open queue-view request as JSON.
        #[arg(long)]
        view: Option<String>,
    },
    /// Save the choices for a batch, as the JSON in `controls` of its page.
    Options {
        #[command(flatten)]
        batch: Batch,
        json: String,
    },
    /// sum, overwrite or zero the plays a track already has.
    CountMode {
        uri: String,
        #[arg(value_parser = word::<CountMode>)]
        mode: CountMode,
    },
    /// Show search terms in the importer.
    SearchTerms {
        #[arg(action = clap::ArgAction::Set)]
        show: bool,
    },
    /// Choose matches, each as ROW=URI.
    Select {
        batch: u32,
        #[arg(required = true, value_parser = pair)]
        matches: Vec<(String, String)>,
    },
    /// Find albums for a batch with tracks from several.
    SearchAlbums {
        batch: u32,
        artist: String,
        query: String,
    },
    /// Show how an album would match.
    PreviewAlbum(AlbumMatch),
    AddAlbum(AlbumMatch),
    RemoveAlbum(AlbumMatch),
    /// Import an added album, or use it only for matching.
    IncludeAlbum {
        #[command(flatten)]
        album: AlbumMatch,
        #[arg(action = clap::ArgAction::Set)]
        include: bool,
    },
    /// Match a batch against several albums.
    MatchSeveral(Batch),
    /// Search for another track for one row.
    ChangeTrack {
        batch: u32,
        row: String,
        query: String,
    },
    /// Search for another album for the batch of a row.
    ChangeAlbum {
        batch: u32,
        row: String,
        query: String,
    },
    /// Accept a batch. As a single command, waits until it is applied.
    Accept {
        #[command(flatten)]
        batch: Batch,
        /// Rows to accept. Otherwise every row with a match.
        #[arg(long)]
        row: Vec<String>,
        /// Also archive the rows that are not accepted.
        #[arg(long)]
        archive_rest: bool,
        /// JSON as for `options`. Otherwise the saved choices.
        #[arg(long)]
        options: Option<String>,
    },
    /// Try a failed batch again.
    Retry {
        batch: u32,
    },
    /// Accept every batch with a confident match.
    AcceptAll {
        /// Only count them.
        #[arg(long)]
        preview: bool,
    },
}

fn pair(value: &str) -> Result<(String, String), String> {
    let (row, uri) = value.split_once('=').ok_or("expected ROW=URI")?;
    Ok((row.into(), uri.into()))
}
