//! Everything the API can do must be possible from the command line.
use crate::{
    args::{Action, Cli},
    run::request,
};
use clap::{CommandFactory, Parser};
use retune_app::api::method_names;
use std::collections::BTreeSet;

const COMMANDS: &[&str] = &[
    "tracks words --artist A --never-played --rated",
    "values",
    "genres",
    "rate-track 1 5",
    "disable 1",
    "rate-album A B 4",
    "track 1",
    "merge preview 1 2",
    r#"merge apply 1 2 --target u --revision r --edit {"name":"N","artist":"A","album":"B","genre":"G","rating":null,"playCount":{"mode":"sum"}}"#,
    "merge undo 1",
    "remove 1",
    "removed",
    "restore u",
    "edit 1 --name N",
    "edit 1 2 --genre G",
    "settings show",
    "settings cache-usage",
    "settings clear-cache",
    "settings set {}",
    "spotify state",
    "spotify connect",
    "spotify authorize-playback",
    "spotify disconnect",
    "spotify sync",
    "spotify sync-status",
    "spotify search words",
    "spotify album u",
    "spotify artist a",
    "spotify following a",
    "spotify followed",
    "spotify follow a",
    "spotify artist-albums a",
    "spotify save-album u N A",
    "spotify unsave-album u",
    "spotify save-tracks u",
    "spotify save-tracks u v",
    "spotify unsave-track u",
    "playlist list",
    "playlist shadow-candidates",
    "playlist shadow p",
    "playlist stop-shadowing p",
    "playlist refresh-shadows",
    r#"spotify route {"query":"jazz","navigation":[],"action":{"kind":"restore","uri":"u"}}"#,
    "spotify destination u album",
    "playlist order p q",
    "playlist delete p",
    "playlist create N",
    "playlist open p --sort name",
    "playlist tracks p",
    "playlist tracks p --sort name",
    "playlist add p u",
    "playlist add-album p u",
    "playlist move p 3 0",
    "playlist remove p 0",
    "play library",
    "pending-play --cancel",
    "toggle",
    "toggle u",
    "next",
    "previous",
    "seek 10",
    "volume 50",
    "repeat all",
    "shuffle true",
    "artwork u",
    "lastfm state",
    "lastfm connect",
    "lastfm finish",
    "lastfm disconnect",
    "import state",
    "import queue",
    "import keep-open true",
    "import page 1 A B",
    "import combine 1 2",
    "import rename 1 A B N",
    "import start",
    "lastfm sync",
    "lastfm sync-status",
    "import review 1 A B skip-album",
    r#"import review 1 A B archive-batch --view {"kind":"open","sort":"plays","query":"","archived":false}"#,
    r#"import options 1 A B {"scope":"s","importContent":true,"includeHistoricalPlayCounts":true,"wholeAlbum":false,"genre":"G","rating":null}"#,
    "import count-mode u overwrite",
    "import search-terms true",
    "import select 1 row=u",
    "import select 1 row=u other=v",
    "import search-albums 1 A words",
    "import preview-album 1 A u",
    "import add-album 1 A u",
    "import remove-album 1 A u",
    "import include-album 1 A u false",
    "import match-several 1 A B",
    "import change-track 1 row words",
    "import change-album 1 row words",
    "import accept 1 A B",
    "import retry 1",
    "import accept-all --preview",
    "import accept-all",
    "add-files music",
    "backup export b.json",
    "backup merge b.json",
    "backup replace b.json --yes",
    "status",
    "wait",
    "queue",
    "enqueue 1 spotify:track:a",
    "jump 0",
    "play playlist p --sort name",
    "play tracks 1 spotify:track:a",
    "pending-play",
    "pause",
    "resume",
    "stop",
    r#"import queue-view {"kind":"open","sort":"plays","query":"","archived":false}"#,
    "enable 1",
];

fn parse(line: &str) -> Result<Cli, clap::Error> {
    Cli::try_parse_from(["retune"].into_iter().chain(line.split(' ')))
}

#[test]
fn every_request_has_a_command() {
    Cli::command().debug_assert();
    let mut missing: BTreeSet<_> = method_names().iter().cloned().collect();
    // Only a window asks another one for something.
    assert!(missing.remove("showLastfmSettings"));
    for line in COMMANDS {
        let cli = parse(line).unwrap_or_else(|error| panic!("{line}: {error}"));
        let Some(Action::Command(command)) = cli.action else {
            panic!("{line} is not a request");
        };
        let request = request(*command).unwrap_or_else(|error| panic!("{line}: {error}"));
        missing.remove(&request.method());
    }
    assert_eq!(missing, BTreeSet::new(), "without a command");
    assert!(parse("backup replace b.json").is_err(), "needs --yes");
}
