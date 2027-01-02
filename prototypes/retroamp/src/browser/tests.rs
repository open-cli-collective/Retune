//! Clicks and types in the window that ML opens.
use super::{spotify::*, *};
use crate::player::tests::{silence, Rig, BUTTONS, PLAY};
use gpui::{ClipboardItem, WindowHandle};
use retune_app::api::{
    AlbumPageTrackView, AlbumPageView, ArtistAlbumsPage, ConnectionState, RatingView, SearchAlbum,
    SearchArtist, SearchGroup, SearchResults, SearchTrack,
};
use std::{path::Path, time::Instant};

pub(super) const ML: (f32, f32) = (190., 61.);

impl Rig {
    #[track_caller]
    pub(super) fn open_library(&mut self) -> WindowHandle<Browser> {
        self.wait("the other window", |player| player.library.is_some());
        let window = self.read(|player| player.library).unwrap();
        self.at = window.into();
        window
    }

    pub(super) fn see<T>(
        &mut self,
        window: WindowHandle<Browser>,
        see: impl FnOnce(&mut Browser, &mut Context<Browser>) -> T,
    ) -> T {
        self.cx
            .update_window(window.into(), |root, _, cx| {
                root.downcast::<Browser>().unwrap().update(cx, see)
            })
            .unwrap()
    }

    #[track_caller]
    fn until(
        &mut self,
        window: WindowHandle<Browser>,
        what: &str,
        done: impl Fn(&Browser, &Context<Browser>) -> bool,
    ) {
        let start = Instant::now();
        loop {
            self.cx.run_until_parked();
            if self.see(window, |browser, cx| done(browser, cx)) {
                return;
            }
            if start.elapsed() > Duration::from_secs(8) {
                let message = self.see(window, |browser, _| browser.message.clone());
                panic!("{what}: {message:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn click_in(&mut self, (left, top, width, height): Area) {
        self.click(left + width / 2., top + height / 2.);
    }

    /// Clicks a button of the bottom row, which must be there.
    #[track_caller]
    fn choose(&mut self, window: WindowHandle<Browser>, action: Action) {
        let buttons = |root: gpui::AnyView, window: &mut Window, cx: &mut gpui::App| {
            root.downcast::<Browser>().unwrap().read(cx).buttons(window)
        };
        let buttons = self.cx.update_window(window.into(), buttons).unwrap();
        let button = buttons.iter().find(|(other, _)| *other == action);
        self.click_in(button.unwrap_or_else(|| panic!("no {action:?}")).1);
    }

    fn type_in(&mut self, text: &str) {
        for letter in text.chars() {
            let key = if letter == ' ' {
                "space".into()
            } else {
                letter.to_string()
            };
            self.key(key.leak());
        }
    }
}

/// Drags the grip until the window is that much larger than it was at first.
fn resize(rig: &mut Rig, window: WindowHandle<Browser>, width: f32, height: f32) {
    use crate::player::tests::skin;
    let now = rig.see(window, |browser, _| browser.extra);
    let corner = |width: f32, height: f32| skin(WIDTH - 4. + width, HEIGHT - 4. + height);
    rig.press(corner(now.width, now.height));
    rig.drag(corner(width, height));
    rig.let_go(corner(width, height));
    rig.cx.run_until_parked();
    rig.redraw();
}

/// The middle of a visible row.
fn line((left, top, _, _): Area, pane: Pane, row: usize) -> (f32, f32) {
    let height = if pane == Pane::Side { SIDE_ROW } else { ROW };
    (
        left + 30.,
        top + header(pane) + 2. + height * (row as f32 + 0.5),
    )
}

fn labels(browser: &Browser) -> Vec<String> {
    let choices = browser.choices();
    choices.into_iter().map(|choice| choice.label).collect()
}

/// What a list shows, a cell after the other.
fn list(browser: &Browser, pane: Pane) -> Vec<Vec<String>> {
    let shown = |cell: Cell| match cell {
        Cell::Text(text) => text.trim().to_owned(),
        Cell::Stars(stars) => format!("{stars} stars"),
    };
    let rows = (0..browser.len(pane)).filter_map(|row| browser.row(pane, row, None));
    rows.map(|row| row.cells.into_iter().map(shown).collect())
        .collect()
}

fn first(browser: &Browser, pane: Pane) -> Vec<String> {
    let rows = list(browser, pane).into_iter();
    rows.map(|mut cells| cells.swap_remove(0)).collect()
}

fn titles(browser: &Browser) -> Vec<String> {
    let rows = list(browser, Pane::Tracks).into_iter();
    rows.map(|mut cells| cells.swap_remove(1)).collect()
}

fn genre(artist: &str) -> &'static str {
    match artist {
        "The Beatles" => "Rock",
        _ => "Trip Hop",
    }
}

fn music(folder: &Path) {
    for (at, (artist, album, year, name, secs)) in [
        ("Massive Attack", "Mezzanine", "1998", "Angel", 379),
        ("Massive Attack", "Mezzanine", "1998", "Teardrop", 330),
        (
            "Massive Attack",
            "Blue Lines",
            "1991",
            "Safe From Harm",
            318,
        ),
        ("Lamb", "Lamb", "1996", "Górecki", 390),
        ("The Beatles", "Help!", "1965", "Yesterday", 125),
        ("Portishead", "Dummy", "1994", "Roads", 302),
        ("Portishead", "Dummy", "1994", "Glory Box", 306),
    ]
    .into_iter()
    .enumerate()
    {
        let tags = [
            ("INAM", name),
            ("IART", artist),
            ("IPRD", album),
            ("ICRD", year),
            ("IGNR", if artist == "Lamb" { "" } else { genre(artist) }),
        ];
        silence(&folder.join(format!("{at}.wav")), secs, &tags);
    }
}

#[test]
fn the_library_finds_plays_and_adds_music() {
    let mut rig = Rig::open();
    rig.press(crate::player::tests::skin(117., 61.));
    rig.let_go(crate::player::tests::skin(117., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0);
    let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    music(folder.path());
    rig.add_music(folder.path());
    rig.wait("playing", |p| {
        p.state.is_playing && p.state.queue_length == 7
    });
    let player = rig.at;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 7);
    rig.see(window, |browser, _| {
        assert_eq!(browser.tab, Tab::Library);
        assert_eq!(
            list(browser, Pane::Artists),
            [
                ["All (4 artists)", "7"],
                ["Lamb", "1"],
                ["Massive Attack", "3"],
                ["Portishead", "2"],
                ["The Beatles", "1"],
            ]
        );
        assert_eq!(labels(browser), ["PLAY", "+ ADD", "COLUMNS"]);
        assert_eq!(browser.mine.info(), "7 tracks, 35:50");
    });

    // A rating written by a different client emits no shell event. The
    // library observer patches the existing rows, even with no player change.
    let id = tasks::block_on(
        rig.services
            .track_list(retune_app::api::ListSource::Library),
    )
    .unwrap()
    .get(0)
    .unwrap()
    .id
    .unwrap();
    for expected in [4, 0] {
        tasks::block_on(rig.services.click_track_star(id, 4)).unwrap();
        rig.until(window, "rating patch", |browser, _| {
            browser.mine.test_rating(id) == Some(expected)
        });
    }
    // An artist, in the order the albums came out, then one of them.
    let [artists, albums, tracks] = [Pane::Artists, Pane::Albums, Pane::Tracks]
        .map(|pane| rig.see(window, |browser, _| browser.area(pane)));
    let (x, y) = line(artists, Pane::Artists, 2);
    rig.click(x, y);
    rig.see(window, |browser, _| {
        assert_eq!(
            list(browser, Pane::Albums),
            [
                ["All (2 albums)", ""],
                ["Blue Lines", "1991"],
                ["Mezzanine", "1998"]
            ]
        );
    });
    let (x, y) = line(albums, Pane::Albums, 2);
    rig.click(x, y);
    assert_eq!(
        rig.see(window, |browser, _| titles(browser)),
        ["Angel", "Teardrop"]
    );
    let (x, y) = line(tracks, Pane::Tracks, 1);
    rig.click(x, y);
    rig.picture("library.png");

    // It adds the selected line only, and plays from there.
    rig.choose(window, Action::Add);
    rig.wait("added", |p| p.state.queue_length == 8 && p.state.is_playing);
    // The list under the player then points at what plays.
    let library = std::mem::replace(&mut rig.at, player);
    rig.click(252., 61.);
    rig.at = library;
    rig.wait("opened", |p| p.playlist.rows.selected == Some(0));
    rig.choose(window, Action::Play);
    rig.wait("the second of two", |p| {
        p.state.queue_length == 2 && p.state.name.as_deref() == Some("Teardrop")
    });
    rig.wait("the second row", |p| {
        p.playlist.len() == 2 && p.playlist.rows.selected == Some(1)
    });

    // It filters while someone types, also with accents, and then clears.
    rig.click(200., 23.);
    rig.type_in("górecki");
    rig.see(window, |browser, cx| {
        assert_eq!(browser.mine.search.read(cx).text(), "górecki");
        assert_eq!(titles(browser), ["Górecki"]);
        assert_eq!(first(browser, Pane::Artists), ["All (1 artist)", "Lamb"]);
    });
    rig.key("backspace");
    rig.key("left");
    rig.key("delete");
    assert_eq!(
        rig.see(window, |browser, cx| browser
            .mine
            .search
            .read(cx)
            .text()
            .to_owned()),
        "górec"
    );
    rig.key(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    rig.key("backspace");
    rig.see(window, |browser, _| {
        assert_eq!(browser.len(Pane::Tracks), 7)
    });

    // The names of the columns sort, and again the other way around.
    for order in [["Angel", "Glory Box"], ["Yesterday", "Teardrop"]] {
        rig.click(tracks.0 + 60., tracks.1 + 5.);
        rig.until(window, "sorted", |browser, _| titles(browser)[..2] == order);
    }

    // The arrow keys belong to the list that was clicked last.
    let (x, y) = line(tracks, Pane::Tracks, 0);
    rig.click(x, y);
    rig.key("down");
    rig.see(window, |browser, _| {
        assert_eq!(browser.mine.rows(Pane::Tracks).selected, Some(1));
    });

    let (x, y) = line(SIDE, Pane::Side, 6);
    rig.click(x, y);
    rig.until(window, "never played", |browser, _| {
        browser.mine.info().starts_with("7 tracks")
    });
    let (x, y) = line(SIDE, Pane::Side, 5);
    rig.click(x, y);
    // Until it is read, PLAY must not play the songs of the last view.
    rig.see(window, |browser, _| {
        assert_eq!(browser.mine.info(), "Loading...");
        assert!(titles(browser).is_empty());
    });
    rig.until(window, "top rated", |browser, _| {
        browser.mine.info() == "0 tracks, 0:00"
    });
    tasks::block_on(rig.services.click_track_star(id, 4)).unwrap();
    rig.until(window, "rating changes membership", |browser, _| {
        browser.len(Pane::Tracks) == 1
    });
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn the_user_chooses_the_lists_and_columns() {
    use columns::tests::at;
    let mut rig = Rig::open();
    rig.press(crate::player::tests::skin(117., 61.));
    rig.let_go(crate::player::tests::skin(117., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0);
    let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    music(folder.path());
    rig.add_music(folder.path());
    rig.wait("playing", |p| p.state.queue_length == 7);
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 7);
    let switch = |rig: &mut Rig, list, name| {
        let (x, y) = rig.see(window, |browser, _| at(browser, list, name));
        rig.click(x, y);
    };
    let names = |browser: &Browser| {
        let columns = browser.shown().columns(browser.area(Pane::Tracks).2);
        columns.iter().map(|column| column.0).collect::<Vec<_>>()
    };
    use Heading::{Genre, Number, Plays, Rating, Time, Title};
    let search = |rig: &mut Rig, text: &str| {
        rig.click(200., 23.);
        rig.type_in(text);
    };
    let clear = |rig: &mut Rig, letters| {
        for _ in 0..letters {
            rig.key("backspace");
        }
    };

    // Without genres in view, their names find nothing.
    search(&mut rig, "trip");
    assert_eq!(rig.see(window, |browser, _| browser.len(Pane::Tracks)), 0);
    clear(&mut rig, 4);

    rig.choose(window, Action::Columns);
    switch(&mut rig, true, "GENRE");
    // It stays open for the next one. Something has to go for this one.
    switch(&mut rig, false, "GENRE");
    rig.picture("library-columns.png");
    rig.see(window, |browser, _| {
        assert!(browser.choosing);
        assert_eq!(names(browser), [Number, Title, Genre, Time, Plays]);
    });
    // A click elsewhere only closes it.
    let tracks = rig.see(window, |browser, _| browser.area(Pane::Tracks));
    let (x, y) = line(tracks, Pane::Tracks, 8);
    rig.click(x + 250., y);
    rig.see(window, |browser, _| {
        assert!(!browser.choosing);
        assert_eq!(browser.mine.rows(Pane::Tracks).selected, None);
        assert_eq!(
            first(browser, Pane::Genres),
            ["All (2 genres)", "No genre", "Rock", "Trip Hop"]
        );
    });
    rig.picture("library-genres.png");

    // Each list narrows the next ones.
    let choose = |rig: &mut Rig, pane, row| {
        let area = rig.see(window, |browser, _| browser.area(pane));
        let (x, y) = line(area, pane, row);
        rig.click(x, y);
    };
    choose(&mut rig, Pane::Genres, 3);
    let artists = |browser: &Browser| first(browser, Pane::Artists);
    rig.see(window, |browser, _| {
        assert_eq!(
            artists(browser),
            ["All (2 artists)", "Massive Attack", "Portishead"]
        );
        assert_eq!(browser.len(Pane::Tracks), 5);
        assert_eq!(list(browser, Pane::Tracks)[0][2], "Trip Hop");
    });
    choose(&mut rig, Pane::Artists, 2);
    choose(&mut rig, Pane::Genres, 1);
    rig.see(window, |browser, _| {
        assert_eq!(artists(browser), ["All (1 artist)", "Lamb"]);
        assert_eq!(titles(browser), ["Górecki"]);
        assert_eq!(list(browser, Pane::Tracks)[0][2], "");
    });
    choose(&mut rig, Pane::Genres, 0);
    search(&mut rig, "trip");
    assert_eq!(rig.see(window, |browser, _| browser.len(Pane::Tracks)), 5);
    clear(&mut rig, 4);
    // The name for none is not a genre to find.
    search(&mut rig, "uncat");
    assert_eq!(rig.see(window, |browser, _| browser.len(Pane::Tracks)), 0);
    clear(&mut rig, 5);

    // A list that goes takes its choice along, and the tracks get its room.
    choose(&mut rig, Pane::Genres, 2);
    assert_eq!(rig.see(window, |browser, _| browser.len(Pane::Tracks)), 1);
    rig.choose(window, Action::Columns);
    for name in ["GENRE", "ARTIST", "ALBUM"] {
        switch(&mut rig, true, name);
    }
    switch(&mut rig, false, "#");
    rig.key("escape");
    rig.see(window, |browser, _| {
        assert!(!browser.choosing);
        assert_eq!(browser.len(Pane::Tracks), 7);
        assert_eq!(browser.area(Pane::Tracks).3, 202.);
        assert_eq!(browser.rows(Pane::Tracks).unwrap().shown, 21);
    });
    rig.picture("library-tracks-only.png");
    let left = rig.see(window, |browser, _| names(browser));
    assert_eq!(left, [Title, Genre, Time, Plays, Rating]);

    // Sorted by the new column too, with names from A.
    let genre = tracks.0 + widths(&rig.see(window, |b, _| b.shown().columns(290.)), 290.)[0];
    rig.click(genre + 20., 43.);
    rig.until(window, "sorted", |browser, _| {
        let last = list(browser, Pane::Tracks).pop().unwrap();
        list(browser, Pane::Tracks)[5][1] == "Trip Hop" && last[1] != "Rock"
    });

    let mut rig = rig.restart();
    let window = rig.open_library();
    rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 7);
    assert_eq!(rig.see(window, |browser, _| names(browser)), left);
    assert_eq!(
        rig.see(window, |browser, _| browser.shown().lists().len()),
        0
    );
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn an_empty_player_leads_to_connecting() {
    let mut rig = Rig::open();
    rig.wait("empty", |p| p.title() == "Connect Spotify to start");
    let player = rig.at;
    rig.click(PLAY, BUTTONS);
    let window = rig.open_library();
    rig.until(window, "connect", |browser, _| {
        browser.tab == Tab::Spotify && browser.screen() == Screen::Connect
    });

    let message = |rig: &mut Rig| {
        let message = rig.see(window, |browser, _| browser.message.clone());
        message.unwrap_or_default().to_string()
    };
    rig.click_in(CONNECT);
    assert_eq!(message(&mut rig), "Paste the Client ID first");
    rig.click_in(COPY_ADDRESS);
    let copied = rig.cx.update(|cx| cx.read_from_clipboard()).unwrap();
    assert_eq!(copied.text().unwrap(), "http://127.0.0.1:8898/callback");
    rig.cx
        .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(" 0123abcd\n".into())));
    rig.click_in(PASTE);
    let pasted = rig.see(window, |browser, cx| {
        browser.message = None;
        browser.spotify.client_id.read(cx).text().to_owned()
    });
    assert_eq!(pasted, "0123abcd");
    rig.picture("connect.png");

    // Closing it leaves the player, and ML opens it where it was.
    rig.click(WIDTH - 13., 8.);
    rig.wait("closed", |p| p.library.is_none());
    rig.at = player;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    assert_eq!(rig.see(window, |browser, _| browser.tab), Tab::Spotify);
    rig.at = player;
    rig.click(ML.0, ML.1);
    rig.wait("closed by ML", |p| p.library.is_none());
    tasks::block_on(rig.services.shutdown());
}

fn connection(playback_authorized: bool) -> ConnectionState {
    ConnectionState {
        session_revision: 7,
        connected: true,
        needs_reauth: false,
        playback_authorized,
        missing_scopes: vec![],
    }
}

fn artist(name: &str) -> SearchArtist {
    SearchArtist {
        id: name.to_lowercase(),
        name: name.into(),
        genre: None,
        followers: None,
        image_url: None,
    }
}

fn album(name: &str, kind: &str, year: &str, track_count: u32, in_library: bool) -> SearchAlbum {
    SearchAlbum {
        uri: format!("spotify:album:{name}"),
        name: name.into(),
        artist: "Portishead".into(),
        year: Some(year.into()),
        image_url: None,
        album_type: Some(kind.into()),
        track_count,
        in_library,
    }
}

fn track(name: &str, alb: &str, duration_secs: u64, in_library: bool) -> SearchTrack {
    SearchTrack {
        uri: format!("spotify:track:{name}"),
        name: name.into(),
        artist: "Portishead".into(),
        alb: alb.into(),
        duration_secs,
        image_url: None,
        album_uri: Some(format!("spotify:album:{alb}")),
        in_library,
    }
}

fn group<T>(items: Vec<T>, total: u32) -> SearchGroup<T> {
    SearchGroup {
        next_offset: (total as usize > items.len()).then_some(items.len() as u32),
        items,
        total,
    }
}

pub(super) fn live(saved: bool) -> AlbumPageView {
    let tracks = [
        ("Humming", 387),
        ("Cowboys", 302),
        ("Over", 253),
        ("Roads", 351),
    ];
    let track = |(at, (name, duration_secs)): (usize, (&str, u64))| {
        let mine = name == "Roads";
        AlbumPageTrackView {
            uri: format!("spotify:track:{name}"),
            name: name.into(),
            track_no: Some(at as u32 + 1),
            duration_secs,
            enabled: true,
            track_id: mine.then_some(7),
            saved_individually: mine,
            rating: mine.then_some(RatingView {
                stars: 5,
                explicit: true,
            }),
        }
    };
    AlbumPageView {
        uri: "spotify:album:Roseland NYC Live".into(),
        name: "Roseland NYC Live".into(),
        artist: "Portishead".into(),
        artist_id: "portishead".into(),
        album_type: "Album".into(),
        year: Some("1998".into()),
        image_url: None,
        total_duration_secs: 1293,
        saved_album: saved,
        content_complete: true,
        added_at: None,
        album_rating: None,
        tracks: tracks.into_iter().enumerate().map(track).collect(),
    }
}

/// Nobody is signed in here, so this fills the pages by hand.
#[test]
fn spotify_pages_say_what_each_line_can_do() {
    let mut rig = Rig::open();
    rig.wait("empty", |p| p.title() == "Connect Spotify to start");
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.until(window, "connect", |browser, _| {
        browser.tab == Tab::Spotify && browser.screen() == Screen::Connect
    });

    rig.see(window, |browser, cx| {
        browser.connection_changed(connection(false), cx)
    });
    assert_eq!(
        rig.see(window, |browser, _| browser.screen()),
        Screen::Allow
    );
    rig.picture("allow.png");
    rig.click_in(LATER);
    assert_eq!(
        rig.see(window, |browser, _| browser.screen()),
        Screen::Browse
    );
    rig.picture("spotify-empty.png");

    let releases = [
        album("Third", "Album", "2008", 11, true),
        album("Roseland NYC Live", "Album", "1998", 11, false),
        album("Dummy", "Album", "1994", 11, true),
    ];
    let results = SearchResults {
        artists: group(vec![artist("Portishead"), artist("Beth Gibbons")], 2),
        albums: group(releases.to_vec(), 3),
        tracks: group(
            vec![
                track("Glory Box", "Dummy", 306, true),
                track("Roads - Live", "Roseland NYC Live", 351, false),
            ],
            214,
        ),
    };
    rig.see(window, |browser, cx| {
        browser.spotify.following = ["Beth Gibbons", "Bonobo", "Portishead"].map(artist).into();
        browser.show_results("portishead".into(), results);
        cx.notify();
        assert_eq!(labels(browser), ["OPEN ARTIST", "FOLLOWING"]);
        assert_eq!(
            first(browser, Pane::Side),
            [
                "▾ SEARCHES",
                "portishead",
                "▾ FOLLOWING",
                "Beth Gibbons",
                "Bonobo",
                "Portishead"
            ]
        );
        // Green is in the library.
        let color = |row| browser.row(Pane::Albums, row, None).unwrap().color;
        assert_eq!([color(0), color(1)], [art::GREEN, art::AMBER]);
    });
    rig.picture("search.png");

    // Only one line is selected, and the buttons are about it.
    let area = |rig: &mut Rig, pane| rig.see(window, |browser, _| browser.area(pane));
    let tracks = area(&mut rig, Pane::Tracks);
    for (row, choices) in [
        (0, &["PLAY", "+ ADD", "OPEN ALBUM", "MORE"][..]),
        (1, &["PLAY", "+ ADD", "SAVE TRACK", "OPEN ALBUM", "MORE"]),
    ] {
        let (x, y) = line(tracks, Pane::Tracks, row);
        rig.click(x, y);
        rig.see(window, |browser, _| {
            assert_eq!(labels(browser), choices);
            assert_eq!(browser.spotify.rows(Pane::Artists).unwrap().selected, None);
            assert_eq!(browser.spotify.info(), "2 of 214 tracks");
        });
    }
    rig.picture("search-track.png");
    // Without an account it says so, and nothing else changes.
    rig.choose(window, Action::Save);
    rig.until(window, "not saved", |browser, _| browser.message.is_some());
    assert!(rig.see(window, |browser, _| labels(browser)
        .iter()
        .any(|label| label == "SAVE TRACK")));

    let artists = area(&mut rig, Pane::Artists);
    let (x, y) = line(artists, Pane::Artists, 0);
    rig.double_click(crate::player::tests::skin(x, y));
    rig.see(window, |browser, cx| {
        assert_eq!(browser.spotify.info(), "Loading...");
        let albums = ArtistAlbumsPage {
            albums: releases.to_vec(),
            next_offset: None,
            total: 3,
        };
        let picture = art::Picture::read(&art::tests::cover()).unwrap();
        browser.show_artist("portishead", albums, picture);
        browser.message = None;
        cx.notify();
        assert_eq!(browser.path(), "portishead ▸ Portishead");
        assert_eq!(labels(browser), ["OPEN", "PLAY", "+ ADD"]);
    });
    let list = area(&mut rig, Pane::Tracks);
    let (x, y) = line(list, Pane::Tracks, 1);
    rig.click(x, y);
    assert_eq!(
        rig.see(window, |browser, _| labels(browser)),
        ["OPEN", "PLAY", "+ ADD", "SAVE ALBUM"]
    );
    rig.picture("artist.png");

    rig.choose(window, Action::Open);
    rig.see(window, |browser, cx| {
        browser.show_album("spotify:album:Roseland NYC Live", live(false));
        browser.message = None;
        cx.notify();
        assert_eq!(
            browser.path(),
            "portishead ▸ Portishead ▸ Roseland NYC Live"
        );
        assert_eq!(labels(browser), ["PLAY", "+ ADD", "SAVE TRACK"]);
    });
    rig.key("end");
    assert_eq!(
        rig.see(window, |browser, _| labels(browser)),
        ["PLAY", "+ ADD", "REMOVE TRACK"]
    );
    rig.picture("album.png");

    // Back the way it came.
    for path in ["portishead ▸ Portishead", "portishead"] {
        rig.click(110., 44.);
        assert_eq!(rig.see(window, |browser, _| browser.path()), path);
    }

    // An account from before Retune asked for the artists still browses.
    let artists = area(&mut rig, Pane::Artists);
    let (x, y) = line(artists, Pane::Artists, 0);
    for missing in [
        &["user-follow-read", "user-follow-modify"][..],
        &["user-follow-modify"],
    ] {
        rig.see(window, |browser, cx| {
            let mut old = connection(true);
            old.needs_reauth = true;
            old.missing_scopes = missing.iter().map(|scope| scope.to_string()).collect();
            browser.spotify.following = Arc::new([]);
            browser.connection_changed(old, cx);
            browser.message = None;
            assert_eq!(browser.screen(), Screen::Browse);
            assert_eq!(browser.path(), "portishead");
            assert_eq!(first(browser, Pane::Side).last().unwrap(), "Connect again");
        });
        rig.click(x, y);
        rig.choose(window, Action::Follow);
        rig.see(window, |browser, _| {
            let said = browser.message.as_ref().unwrap();
            assert_eq!(said.as_ref(), "Connect again in the list to follow artists");
        });
    }
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn lists_and_columns_fill_a_window_of_any_size() {
    for (width, height) in [(0., 0.), (1., 9.), (77., 100.), (333., 270.), (1500., 700.)] {
        let extra = Extra { width, height };
        let (right, bottom) = (393. + width, 240. + height);
        for top in [72., 82.] {
            let [side, artists, albums, tracks] =
                [Pane::Side, Pane::Artists, Pane::Albums, Pane::Tracks]
                    .map(|pane| extra.lists_at(pane, top, &[Pane::Artists, Pane::Albums]));
            let ends = |area: Area| (area.0 + area.2, area.1 + area.3);
            assert_eq!(ends(tracks), (right, bottom));
            assert_eq!(ends(albums).0, right);
            assert_eq!(ends(side), (tracks.0 - 4., bottom));
            assert_eq!(ends(artists), (albums.0 - 3., tracks.1 - 4.));
            assert_eq!(artists.0, tracks.0);
            // Any of the lists fill the same room.
            let all = [Pane::Genres, Pane::Artists, Pane::Albums];
            for tops in [&all[..], &all[..2], &all[1..], &all[..1], &all[2..]] {
                let mut left = tracks.0;
                for &pane in tops {
                    let area = extra.lists_at(pane, top, tops);
                    assert_eq!((area.0, area.1, area.3), (left, 38., artists.3));
                    assert!(area.2 >= 85. && area.2.fract() == 0.);
                    left = area.0 + area.2 + 3.;
                }
                assert_eq!(left - 3., right);
                assert_eq!(extra.lists_at(Pane::Tracks, top, tops), tracks);
            }
            let alone = extra.lists_at(Pane::Tracks, top, &[]);
            assert_eq!((alone.1, ends(alone)), (38., (right, bottom)));
            let columns = widths(&Shown::default().columns(tracks.2), tracks.2);
            assert_eq!(columns.iter().sum::<f32>(), tracks.2);
            assert!(columns.iter().all(|width| width.fract() == 0.));
        }
    }
    let shared = [
        (Heading::Nothing, 10., false, 2.),
        (Heading::Nothing, 10., true, 0.),
        (Heading::Nothing, 10., false, 1.),
    ];
    assert_eq!(widths(&shared, 40.), [17., 10., 13.]);
}

#[test]
fn both_windows_open_as_large_as_they_were_left() {
    use crate::{player::tests::skin, playlist::PANEL_HEIGHT};
    let bottom = crate::player::HEIGHT + PANEL_HEIGHT - 4.;
    let mut rig = Rig::open();
    let player = rig.at;
    rig.key("p");
    rig.press(skin(100., bottom + 3.));
    rig.drag(skin(100., bottom + 3. + 27.));
    rig.let_go(skin(100., bottom + 3. + 27.));
    assert_eq!(rig.read(|p| p.playlist.rows.shown), 16);
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    resize(&mut rig, window, 61., 30.);
    let left = Extra {
        width: 61.,
        height: 27.,
    };
    assert_eq!(rig.see(window, |browser, _| browser.extra), left);

    // Both were open, and only the library was resized last.
    let mut rig = rig.restart();
    let window = rig.open_library();
    rig.redraw();
    assert_eq!(rig.see(window, |browser, _| browser.extra), left);
    assert!(rig.read(|p| p.playlist.open));
    assert_eq!(rig.read(|p| p.playlist.rows.shown), 16);

    // The playlist does not forget the library, which is closed this time.
    rig.at = player;
    rig.click(ML.0, ML.1);
    rig.wait("closed", |player| player.library.is_none());
    let mut rig = rig.restart();
    rig.press(skin(100., bottom + 3. + 27.));
    rig.drag(skin(100., bottom + 3.));
    rig.let_go(skin(100., bottom + 3.));
    let mut rig = rig.restart();
    assert_eq!(rig.read(|p| p.playlist.rows.shown), 13);
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.redraw();
    assert_eq!(rig.see(window, |browser, _| browser.extra), left);
}

#[test]
fn what_was_open_opens_again() {
    use crate::player::Player;
    let open = |p: &Player| (p.playlist.open, p.lastfm.open, p.library.is_some());
    let mut rig = Rig::open();
    let player = rig.at;
    rig.key("p");
    rig.key("f");
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.see(window, |browser, cx| browser.show(Tab::Spotify, cx));

    // Quitting closes every window, but that is not what the user left.
    for _ in 0..2 {
        rig = rig.restart();
        let window = rig.open_library();
        assert_eq!(rig.read(open), (true, true, true));
        assert_eq!(rig.see(window, |browser, _| browser.tab), Tab::Spotify);
        rig.at = player;
        let shown = rig.cx.update_window(player, |_, window, _| window.bounds());
        let height = rig.read(|p| p.height()) * SCALE;
        assert_eq!(shown.unwrap().size.height, gpui::px(height));
    }

    // Only what the user closes stays closed.
    rig.key("f");
    rig.click(ML.0, ML.1);
    rig.wait("closed", |player| player.library.is_none());
    let mut rig = rig.restart();
    rig.cx.run_until_parked();
    assert_eq!(rig.read(open), (true, false, false));
    rig.key("p");
    let mut rig = rig.restart();
    rig.cx.run_until_parked();
    assert_eq!(rig.read(open), (false, false, false));
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    assert_eq!(rig.see(window, |browser, _| browser.tab), Tab::Spotify);
}

#[test]
fn only_the_spotify_tab_asks_spotify() {
    let mut rig = Rig::open();
    rig.key("m");
    let window = rig.open_library();
    rig.until(window, "ready", |browser, _| {
        browser.screen() == Screen::Connect
    });
    let asked = rig.see(window, |browser, cx| {
        browser.show(Tab::Library, cx);
        browser.connection_changed(connection(true), cx);
        let before = browser.spotify.reading_following.is_some();
        browser.show(Tab::Spotify, cx);
        (before, browser.spotify.reading_following.is_some())
    });
    assert_eq!(asked, (false, true));

    // It fails without an account, and is asked again at the next look.
    rig.until(window, "failed", |browser, _| {
        browser.message.is_some() && browser.spotify.reading_following.is_none()
    });
    let again = rig.see(window, |browser, cx| {
        browser.show(Tab::Library, cx);
        browser.show(Tab::Spotify, cx);
        browser.spotify.reading_following.is_some()
    });
    assert!(again);
}

#[test]
fn a_smaller_screen_does_not_change_what_was_chosen() {
    let folder = tempfile::tempdir().unwrap();
    let saved = r#"{"playlistRows":60,"library":{"width":900,"height":802}}"#;
    let file = folder.path().join("retroamp.json");
    std::fs::write(&file, saved).unwrap();
    let mut rig = Rig::open_in(folder);
    let first = rig.at;
    // The display of the tests has 1920 x 1080 points.
    rig.key("p");
    let rows = rig.read(|p| (p.playlist.rows.shown, p.playlist_rows));
    assert_eq!(rows, (39, 60));
    let mut rig = rig.restart();
    let rows = rig.read(|p| (p.playlist.rows.shown, p.playlist_rows));
    assert_eq!(rows, (39, 60));
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.redraw();
    let library = rig.see(window, |browser, _| browser.extra);
    assert_eq!(HEIGHT + library.height, 532.);

    // A click on either grip is no choice.
    let saved = std::fs::read_to_string(&file).unwrap();
    let library_now = (library.width, library.height);
    resize(&mut rig, window, library_now.0, library_now.1);
    let player = rig.read(|p| p.height());
    rig.at = first;
    let grip = crate::player::tests::skin(crate::player::WIDTH - 4., player - 4.);
    rig.press(grip);
    rig.let_go(grip);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    rig.at = window.into();

    // Only what the user drags is saved anew.
    resize(&mut rig, window, 100., 90.);
    let saved = std::fs::read_to_string(file).unwrap();
    assert!(saved.contains(r#""playlistRows":60"#), "{saved}");
    assert!(saved.contains(r#""width":500.0"#), "{saved}");
}

#[test]
fn a_larger_library_shows_more_of_it() {
    let mut rig = Rig::open();
    rig.press(crate::player::tests::skin(117., 61.));
    rig.let_go(crate::player::tests::skin(117., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0);
    let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    music(folder.path());
    rig.add_music(folder.path());
    rig.wait("playing", |p| p.state.queue_length == 7);
    let player = rig.at;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 7);
    let shown = |browser: &Browser| {
        [Pane::Side, Pane::Artists, Pane::Albums, Pane::Tracks]
            .map(|pane| browser.rows(pane).unwrap().shown)
    };
    assert_eq!(rig.see(window, |browser, _| shown(browser)), [19, 7, 7, 11]);

    // Any width, and whole rows: one for the top lists, two for the tracks.
    resize(&mut rig, window, 61., 30.);
    rig.picture("library-larger.png");
    rig.see(window, |browser, _| {
        assert_eq!(
            browser.extra,
            Extra {
                width: 61.,
                height: 27.
            }
        );
        assert_eq!(shown(browser), [22, 8, 8, 13]);
    });
    resize(&mut rig, window, 240., 144.);
    rig.picture("library-wide.png");
    // Every control moved along with the corner it is in.
    let tracks = rig.see(window, |browser, _| {
        assert_eq!(
            list(browser, Pane::Tracks)[0][1..4],
            ["Górecki", "Lamb", "Lamb"]
        );
        browser.area(Pane::Tracks)
    });
    rig.click(tracks.0 + 20. + 200., tracks.1 + 5.);
    let artists = |browser: &Browser| {
        let rows = list(browser, Pane::Tracks).into_iter();
        rows.map(|row| row[2].clone()).collect::<Vec<_>>()
    };
    rig.until(window, "sorted by artist", |browser, _| {
        artists(browser)[1..5]
            == [
                "Massive Attack",
                "Massive Attack",
                "Massive Attack",
                "Portishead",
            ]
    });
    rig.click(tracks.0 + 20. + 200., tracks.1 + 5.);
    rig.until(window, "and the other way around", |browser, _| {
        artists(browser)[6] == "Lamb"
    });
    let (x, y) = line(tracks, Pane::Tracks, 1);
    rig.click(x, y);
    assert_eq!(
        rig.see(window, |browser, _| browser
            .mine
            .rows(Pane::Tracks)
            .selected),
        Some(1)
    );
    rig.choose(window, Action::Add);
    rig.until(window, "added", |browser, _| browser.message.is_some());

    // The other tab has the same size, also for what opens later.
    rig.see(window, |browser, cx| {
        browser.show(Tab::Spotify, cx);
    });
    rig.see(window, |browser, cx| {
        browser.connection_changed(connection(false), cx)
    });
    rig.picture("spotify-wide-allow.png");
    rig.see(window, |browser, cx| {
        browser.connection_changed(connection(true), cx);
        let results = SearchResults {
            artists: group(vec![artist("Portishead"), artist("Beth Gibbons")], 2),
            albums: group(vec![album("Third", "Album", "2008", 11, true)], 1),
            tracks: group(vec![track("Glory Box", "Dummy", 306, true)], 214),
        };
        browser.show_results("portishead".into(), results);
        browser.message = None;
        assert_eq!(shown(browser), [34, 11, 11, 23]);
    });
    rig.picture("search-wide.png");
    let artists = rig.see(window, |browser, _| browser.area(Pane::Artists));
    let (x, y) = line(artists, Pane::Artists, 0);
    rig.double_click(crate::player::tests::skin(x, y));
    rig.see(window, |browser, cx| {
        let albums = ArtistAlbumsPage {
            albums: vec![album("Third", "Album", "2008", 11, true)],
            next_offset: None,
            total: 1,
        };
        let picture = art::Picture::read(&art::tests::cover()).unwrap();
        browser.show_artist("portishead", albums, picture);
        browser.message = None;
        cx.notify();
        assert_eq!(browser.rows(Pane::Tracks).unwrap().shown, 28);
    });
    rig.picture("artist-wide.png");

    // It stops at the size it had at first, with everything back in place.
    resize(&mut rig, window, -300., -300.);
    rig.see(window, |browser, _| {
        assert_eq!(browser.extra, Extra::default());
        assert_eq!(browser.rows(Pane::Tracks).unwrap().shown, 12);
    });
    rig.click(110., 44.);
    assert_eq!(rig.see(window, |browser, _| shown(browser)), [19, 6, 6, 12]);

    // The next one opens the way this one was closed.
    resize(&mut rig, window, 50., 90.);
    rig.click(WIDTH + 50. - 13., 8.);
    rig.wait("closed", |player| player.library.is_none());
    rig.at = player;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    assert_eq!(
        rig.see(window, |browser, _| browser.extra),
        Extra {
            width: 50.,
            height: 90.
        }
    );
    tasks::block_on(rig.services.shutdown());
}

/// In the made-up language, whatever has no brackets around it is not translated.
fn untranslated(rig: &mut Rig) -> Vec<String> {
    // Names, and what is written on the buttons of the player.
    const KEPT: [&str; 7] = ["RETROAMP", "RETUNE", "SPOTIFY", "Spotify", "ML", "FM", "PL"];
    let languages = crate::language::Language::all;
    let named = |text: &str| languages().iter().any(|language| language.name() == text);
    let kept = |text: &str| KEPT.contains(&text) || named(text);
    let mut drawn: Vec<_> = rig.drawn().into_keys().collect();
    let date = |text: &str| chrono::NaiveDate::parse_from_str(text, "%b %d, %Y").is_ok();
    drawn.retain(|text| {
        let words = text.contains(char::is_alphabetic) && !date(text);
        words && !text.contains('[') && !kept(text)
    });
    drawn
}

/// Goes through all there is to see, and changes the language while it is open.
#[test]
fn every_language_reaches_every_window_and_fits() {
    use crate::{
        language::Language,
        menus::{GetInfo, ShowPreferences},
    };
    let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    silence(&folder.path().join("4.wav"), 90, &[]);
    let mut rig = Rig::open();
    rig.wait("the account", |p| p.connection.is_some());
    rig.press(crate::player::tests::skin(117., 61.));
    rig.let_go(crate::player::tests::skin(117., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0);
    let player = rig.at;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.at = player;
    rig.key("f");
    rig.key("p");
    rig.menu(ShowPreferences);
    rig.wait("the preferences", |p| p.preferences.window.is_some());
    let preferences = rig.read(|p| p.preferences.window).unwrap();

    let look = |rig: &mut Rig, at: gpui::AnyWindowHandle, language: Language, what: &str| {
        rig.at = at;
        rig.cx.run_until_parked();
        rig.picture(&format!("{}-{what}.png", language.tag()));
        if language == Language::Pseudo {
            assert_eq!(untranslated(rig), Vec::<String>::new(), "{what}");
        }
    };
    for &language in Language::all() {
        rig.speak(language);
        look(&mut rig, player, language, "empty");
        look(&mut rig, window.into(), language, "connect");
        look(&mut rig, preferences.into(), language, "preferences");
    }

    rig.add_music(folder.path());
    rig.wait("playing", |p| p.state.track_id.is_some());
    rig.menu(GetInfo);
    rig.wait("the info", |p| p.info.window.is_some());
    let info = rig.read(|p| p.info.window).unwrap();
    for &language in Language::all() {
        rig.speak(language);
        rig.with(|player, _, _| player.message = None);
        look(&mut rig, player, language, "playing");
        look(&mut rig, info.into(), language, "info");
        let name = |rig: &mut Rig| rig.read(|p| p.playlist.name());
        assert_eq!(name(&mut rig), crate::language::t!("all-music"));
        rig.see(window, |browser, cx| {
            browser.message = None;
            browser.show(Tab::Library, cx);
            browser.choosing = false;
        });
        rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 1);
        // Files without tags have names that Retune made up.
        let artists = rig.see(window, |browser, _| first(browser, Pane::Artists));
        assert_eq!(artists[1], crate::language::t!("unknown-artist"));
        look(&mut rig, window.into(), language, "library");
        rig.see(window, |browser, cx| {
            browser.choosing = true;
            cx.notify();
        });
        look(&mut rig, window.into(), language, "columns");
    }

    let found = || SearchResults {
        artists: group(vec![artist("4")], 214),
        albums: group(vec![album("4", "Album", "1994", 11, false)], 214),
        tracks: group(vec![track("4", "4", 306, false)], 214),
    };
    for &language in Language::all() {
        rig.speak(language);
        let mut page = |what: &str, show: &dyn Fn(&mut Browser, &mut Context<Browser>)| {
            rig.see(window, |browser, cx| {
                show(browser, cx);
                browser.forget_what_was_asked();
                browser.message = None;
                cx.notify();
            });
            look(&mut rig, window.into(), language, what);
        };
        page("allow", &|browser, cx| {
            browser.show(Tab::Spotify, cx);
            browser.connection_changed(connection(false), cx);
            browser.ask_to_allow();
        });
        page("no-search", &|browser, cx| {
            browser.connection_changed(connection(true), cx)
        });
        page("artists", &|browser, _| {
            browser.show_results("4".into(), found())
        });
        page("tracks", &|browser, cx| browser.select(Pane::Tracks, 0, cx));
        page("albums", &|browser, cx| browser.select(Pane::Albums, 0, cx));
        page("album", &|browser, cx| {
            browser.act(Action::Open, cx);
            let mut view = live(true);
            (view.name, view.artist) = ("4".into(), "4".into());
            browser.show_album("spotify:album:4", view);
        });
        page("artist", &|browser, cx| {
            browser.show_results("4".into(), found());
            browser.act(Action::Open, cx);
            let albums = ArtistAlbumsPage {
                albums: vec![album("4", "Album", "1994", 11, false)],
                next_offset: None,
                total: 1,
            };
            let picture = art::Picture::read(&art::tests::cover()).unwrap();
            browser.show_artist("4", albums, picture);
        });
    }
    tasks::block_on(rig.services.shutdown());
}

/// Pictures to look at, in the language of `RETROAMP_LANGUAGE`, or German. All of
/// the music is made up.
#[test]
#[ignore = "makes pictures, and checks nothing that the others do not"]
fn pictures_to_look_at() {
    use crate::{
        language::Language,
        menus::{GetInfo, ShowPreferences},
    };
    let language = std::env::var("RETROAMP_LANGUAGE").unwrap_or("de".into());
    let language = Language::serving(&language).expect("a language that there is");
    let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
    for (at, (artist, album, year, genre, name, secs)) in [
        (
            "Die Nachtschwärmer",
            "Letzte Bahn",
            "1997",
            "Trip Hop",
            "Leuchtreklame",
            268,
        ),
        (
            "Die Nachtschwärmer",
            "Letzte Bahn",
            "1997",
            "Trip Hop",
            "Endstation",
            341,
        ),
        (
            "Die Nachtschwärmer",
            "Letzte Bahn",
            "1997",
            "Trip Hop",
            "Regen auf Glas",
            305,
        ),
        (
            "Die Nachtschwärmer",
            "Morgengrau",
            "2001",
            "Trip Hop",
            "Kaffee um fünf",
            222,
        ),
        ("Kassettenkind", "Seite B", "1989", "Pop", "Bandsalat", 187),
        (
            "Kassettenkind",
            "Seite B",
            "1989",
            "Pop",
            "Zurückspulen",
            201,
        ),
        (
            "Paper Lanterns",
            "Harbour Lights",
            "2004",
            "Indie",
            "Low Tide",
            254,
        ),
        (
            "Paper Lanterns",
            "Harbour Lights",
            "2004",
            "Indie",
            "The Long Pier",
            312,
        ),
        (
            "The Velvet Antennas",
            "Static Bloom",
            "1999",
            "Rock",
            "Satellite Garden",
            276,
        ),
        (
            "The Velvet Antennas",
            "Static Bloom",
            "1999",
            "Rock",
            "Hum",
            198,
        ),
        ("", "", "", "", "Aufnahme 12", 95),
    ]
    .into_iter()
    .enumerate()
    {
        let tags = [
            ("INAM", name),
            ("IART", artist),
            ("IPRD", album),
            ("ICRD", year),
            ("IGNR", genre),
        ];
        silence(&folder.path().join(format!("{at:02}.wav")), secs, &tags);
    }
    let mut rig = Rig::open();
    rig.speak(language);
    let player = rig.at;
    rig.press(crate::player::tests::skin(117., 61.));
    rig.let_go(crate::player::tests::skin(117., 61.));
    rig.wait("volume 0", |p| p.settings.volume == 0);
    rig.key("p");
    rig.key("f");
    rig.add_music(folder.path());
    rig.wait("playing", |p| {
        p.state.is_playing && p.state.queue_length == 11
    });
    rig.with(|player, _, cx| {
        player.rate(4, cx);
        player.message = None;
    });
    rig.wait("rated", |p| {
        p.stars == 4 && p.message.is_none() && p.playlist.len() == 11
    });
    let save = |rig: &mut Rig, at: gpui::AnyWindowHandle, what: &str| {
        rig.at = at;
        rig.cx.run_until_parked();
        rig.picture(&format!("{}-{what}.png", language.tag()));
    };
    save(&mut rig, player, "1-player");

    rig.menu(ShowPreferences);
    rig.wait("the preferences", |p| p.preferences.window.is_some());
    let preferences = rig.read(|p| p.preferences.window).unwrap();
    save(&mut rig, preferences.into(), "5-preferences");
    rig.menu(GetInfo);
    rig.wait("the info", |p| p.info.window.is_some());
    let info = rig.read(|p| p.info.window).unwrap();
    // It reads the track in the background.
    rig.wait("the track", |p| p.stars == 4);
    save(&mut rig, info.into(), "4-info");

    rig.at = player;
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.see(window, |browser, cx| browser.show(Tab::Library, cx));
    rig.until(window, "read", |browser, _| browser.len(Pane::Tracks) == 11);
    resize(&mut rig, window, 160., 0.);
    rig.see(window, |browser, cx| {
        let now = chrono::Local::now().timestamp() as u64;
        for (at, (plays, stars, days)) in [
            (48, 4, 0),
            (31, 5, 1),
            (22, 3, 4),
            (17, 4, 19),
            (12, 3, 47),
            (9, 0, 90),
            (26, 5, 2),
            (5, 2, 210),
            (38, 4, 11),
            (3, 0, 400),
        ]
        .into_iter()
        .enumerate()
        {
            browser.mine.pretend(at, plays, stars, now - 86_400 * days);
        }
        browser.filter(cx);
        browser.select(Pane::Tracks, 1, cx);
    });
    save(&mut rig, window.into(), "2-library");

    let artists = ["The Velvet Antennas", "Velvet Morning"].map(artist);
    let release = |name: &str, kind: &str, year: &str, tracks, mine| SearchAlbum {
        artist: "The Velvet Antennas".into(),
        ..album(name, kind, year, tracks, mine)
    };
    let releases = vec![
        release("Static Bloom", "Album", "1999", 12, true),
        release("Signal Lost", "Album", "2003", 10, false),
        release("Hum", "Single", "1998", 3, false),
        release("Early Transmissions", "Compilation", "2010", 21, false),
    ];
    let song = |name: &str, alb: &str, secs, mine| SearchTrack {
        artist: "The Velvet Antennas".into(),
        ..track(name, alb, secs, mine)
    };
    let tracks = vec![
        song("Hum", "Static Bloom", 198, true),
        song("Satellite Garden", "Static Bloom", 276, true),
        song("Radio Silence", "Signal Lost", 243, false),
        song("Copper Wire", "Signal Lost", 317, false),
    ];
    rig.see(window, |browser, cx| {
        browser.show(Tab::Spotify, cx);
        browser.connection_changed(connection(true), cx);
        browser.spotify.following = ["Paper Lanterns", "The Velvet Antennas"].map(artist).into();
        let results = SearchResults {
            artists: group(artists.to_vec(), 2),
            albums: group(releases.clone(), 4),
            tracks: group(tracks, 1214),
        };
        browser.show_results("velvet".into(), results);
        browser.select(Pane::Tracks, 2, cx);
        browser.forget_what_was_asked();
        browser.message = None;
    });
    save(&mut rig, window.into(), "3-spotify-search");
    rig.see(window, |browser, cx| {
        browser.select(Pane::Artists, 0, cx);
        browser.act(Action::Open, cx);
        let albums = ArtistAlbumsPage {
            albums: releases,
            next_offset: None,
            total: 4,
        };
        let picture = art::Picture::read(&art::tests::cover()).unwrap();
        browser.show_artist("the velvet antennas", albums, picture);
        browser.select(Pane::Tracks, 1, cx);
        browser.forget_what_was_asked();
        browser.message = None;
    });
    save(&mut rig, window.into(), "3-spotify-artist");
    tasks::block_on(rig.services.shutdown());
}

#[test]
fn filtering_keeps_the_second_playlist_occurrence_selected() {
    let data = tempfile::tempdir().unwrap();
    let playlists = serde_json::json!({"playlists":[{
        "id":"mix","name":"Mix","owned":true,"snapshot_id":"one",
        "tracks":["spotify:track:a","spotify:track:b","spotify:track:b"],
        "spotify_tracks":[
            {"uri":"spotify:track:a","name":"First","art":"Artist","alb":"Album","duration":30000},
            {"uri":"spotify:track:b","name":"Repeat","art":"Artist","alb":"Album","duration":30000}
        ]
    }]});
    std::fs::write(data.path().join("playlists.json"), playlists.to_string()).unwrap();
    let mut rig = Rig::open_in(data);
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.until(window, "playlist", |b, _| b.mine.len(Pane::Side) > 8);
    rig.see(window, |b, cx| {
        b.show(Tab::Library, cx);
        b.choose_view(8, cx);
    });
    rig.until(window, "songs", |b, _| b.mine.len(Pane::Tracks) == 3);
    rig.see(window, |b, _| {
        b.mine.rows_mut(Pane::Tracks).selected = Some(2)
    });
    rig.click(200., 23.);
    rig.type_in("repeat");
    rig.see(window, |b, _| {
        assert_eq!(titles(b), ["Repeat", "Repeat"]);
        assert_eq!(b.mine.rows(Pane::Tracks).selected, Some(1));
    });
}

#[test]
fn overlapping_spotify_pages_keep_the_selected_row_and_independent_track_cursor() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../crates/retune-app/src/spotify_browse/search-pages.json"
    ))
    .unwrap();
    let mut rig = Rig::open();
    rig.wait("empty", |p| p.title() == "Connect Spotify to start");
    rig.click(ML.0, ML.1);
    let window = rig.open_library();
    rig.see(window, |browser, cx| {
        browser
            .spotify
            .search
            .update(cx, |field, cx| field.set("a", cx));
        browser.show_results(
            "a".into(),
            serde_json::from_value(fixture["head"].clone()).unwrap(),
        );
        browser.spotify.rows_mut(Pane::Artists).unwrap().selected = Some(1);
        let result = browser
            .spotify
            .apply_test_page(2, serde_json::from_value(fixture["more"].clone()).unwrap());
        assert_eq!(serde_json::to_value(result).unwrap(), fixture["expected"]);
        assert_eq!(
            browser.spotify.rows(Pane::Artists).unwrap().selected,
            Some(1)
        );
        assert_eq!(browser.spotify.len(Pane::Artists), 3);
        assert_eq!(browser.spotify.len(Pane::Albums), 3);
        assert_eq!(browser.spotify.len(Pane::Tracks), 1);
        browser.connection_changed(
            ConnectionState {
                session_revision: 7,
                connected: false,
                ..connection(false)
            },
            cx,
        );
        assert_eq!(browser.spotify.search.read(cx).text(), "");
        assert_eq!(browser.spotify.rows(Pane::Side).unwrap().selected, None);
        assert_eq!(browser.spotify.len(Pane::Tracks), 0);
    });
}
