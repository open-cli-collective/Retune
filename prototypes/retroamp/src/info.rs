//! Get Info: all there is to know about a track, to read.
use crate::{
    art,
    frame::frame,
    language::{self, t},
    player::{lettering, minutes, place, text, Player, SCALE},
};
use chrono::{DateTime, Local};
use gpui::{div, prelude::*, px, App, Context, Div, FocusHandle, Task, Window};
use retune_app::{
    api::{LibrarySources, Services, Track, TrackInfoView, UNCATEGORIZED},
    tasks,
};
use std::sync::Arc;

pub const WIDTH: f32 = 260.;
/// Every line, and three for the last one.
pub const HEIGHT: f32 = 16. * LINE + 51.;
const LINE: f32 = 11.;
const LEFT: f32 = 68.;

/// A track in any of the lists.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    /// Only for one in the library.
    pub id: Option<u64>,
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub secs: u64,
}

struct Line {
    label: String,
    value: String,
    /// The last one is long, and has the rest of the window.
    long: bool,
}

fn line(label: String, value: impl ToString) -> Line {
    Line {
        label,
        value: value.to_string(),
        long: false,
    }
}

/// Where the track is: a file, or something of Spotify.
fn source(path: Option<&str>, uri: &str) -> Line {
    let line = match path {
        Some(path) => line(t!("info-file"), path),
        None => line(t!("info-spotify-id"), uri),
    };
    Line { long: true, ..line }
}

/// Of the library, or only what the list knew, in the language of the user.
struct Shown {
    lines: Vec<Line>,
    stars: u8,
    /// The stars are the album's.
    inherited: bool,
}

pub struct Info {
    services: Arc<Services>,
    focus: FocusHandle,
    about: About,
    shown: Shown,
    reading: Option<Task<()>>,
}

fn local(at: Option<u64>) -> Option<DateTime<Local>> {
    let at = DateTime::from_timestamp(at? as i64, 0)?;
    Some(at.with_timezone(&Local))
}

/// Why the track is in the library.
fn sources(from: &LibrarySources) -> String {
    let mut sources = vec![];
    if from.local_file {
        sources.push(t!("from-file"));
    }
    if from.saved_track == Some(true) {
        sources.push(t!("from-saved-track"));
    }
    let albums = from.saved_albums.iter();
    sources.extend(albums.map(|album| t!("from-saved-album", album = album.as_str())));
    if from.retained || (from.membership_known && sources.is_empty()) {
        sources.push(t!("from-retune"));
    }
    if !from.membership_known && !from.local_file {
        sources.push(t!("from-unknown"));
    }
    sources.join(&t!("list-comma"))
}

/// What the list knew. For a track of the library, only until that is read.
fn outside(about: &About) -> Shown {
    let often = language::often();
    let mut lines = vec![
        line(t!("info-name"), &about.name),
        line(t!("info-artist"), often.name(&about.artist)),
        line(t!("info-album"), often.name(&about.album)),
        line(t!("info-time"), minutes(about.secs)),
    ];
    if about.id.is_none() {
        lines.push(line(t!("info-in-library"), t!("info-not-in-library")));
        lines.push(source(about.uri.strip_prefix("file://"), &about.uri));
    }
    lines.retain(|line| !line.value.is_empty());
    Shown {
        lines,
        stars: 0,
        inherited: false,
    }
}

fn inside(track: Track, info: TrackInfoView) -> Shown {
    let often = language::often();
    let genre = |name: String| match name.as_str() {
        UNCATEGORIZED => often.no_genre.to_string(),
        _ => name,
    };
    let original = info.orig_cat.filter(|original| *original != info.cat);
    let mut genre = genre(info.cat);
    if let Some(original) = original {
        genre = t!("info-other-genre", genre = genre, original = original);
    }
    let number = match (track.disc, track.track) {
        (Some(disc), Some(track)) => t!("info-on-disc", track = track, disc = disc),
        (None, Some(track)) => track.to_string(),
        _ => String::new(),
    };
    let quality = track.bitrate_kbps.map(|rate| t!("bitrate", rate = rate));
    let kind = track.kind.map(|kind| often.kind(&kind).to_string());
    let kind = [kind, quality].into_iter().flatten();
    let skipped = match info.enabled {
        true => String::new(),
        false => t!("info-skipped-why"),
    };
    let region = language::region();
    let played = local(info.last_played_at).map(|at| region.moment(at));
    let played = played.unwrap_or_else(|| t!("info-never"));
    let added = local(info.added_at).map(|at| region.date(at));
    let added = added.unwrap_or_else(|| t!("info-unknown-date"));
    let mut lines = vec![
        line(t!("info-name"), info.name),
        line(t!("info-artist"), often.name(&info.art)),
        line(t!("info-album"), often.name(&info.alb)),
        line(t!("info-track"), number),
        line(t!("info-genre"), genre),
        line(t!("info-time"), minutes(track.duration_secs)),
        line(t!("info-released"), track.release_date.unwrap_or_default()),
        line(
            t!("info-kind"),
            kind.collect::<Vec<_>>().join(&t!("list-comma")),
        ),
        line(t!("info-plays"), info.play_count.to_string()),
        line(t!("info-last-played"), played),
        line(t!("info-added"), added),
        line(t!("info-from"), sources(&info.sources)),
        line(t!("info-skipped"), skipped),
        source(info.local_path.as_deref(), &info.uri),
    ];
    lines.retain(|line| !line.value.is_empty());
    Shown {
        lines,
        stars: info
            .rating
            .map(|rating| rating.stars)
            .or(info.inherited_rating)
            .unwrap_or(0),
        inherited: !info.rating.is_some_and(|rating| rating.explicit)
            && info.inherited_rating.is_some(),
    }
}

impl Info {
    fn new(
        services: Arc<Services>,
        about: About,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            services,
            focus,
            shown: outside(&about),
            about,
            reading: None,
        };
        this.read(cx);
        this
    }

    fn show(&mut self, about: About, cx: &mut Context<Self>) {
        self.shown = outside(&about);
        self.about = about;
        self.read(cx);
        cx.notify();
    }

    /// Again after each change of the library, and of the language.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        let Some(id) = self.about.id else {
            self.shown = outside(&self.about);
            return;
        };
        let services = Arc::clone(&self.services);
        let work = tasks::spawn(async move {
            let info = services.track_info(id).await.ok()?;
            Some((services.track(id)?, info))
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let shown = work.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.shown = match shown {
                    Some((track, info)) => inside(track, info),
                    // It was just removed.
                    None => {
                        this.about.id = None;
                        outside(&this.about)
                    }
                };
                cx.notify();
            });
        }));
    }

    fn line(at: usize, line: &Line) -> Div {
        let top = 23. + at as f32 * LINE;
        let label = (12., top, LEFT - 14., LINE);
        let value = (LEFT, top, WIDTH - LEFT - 12., LINE);
        div()
            .child(text(label, 6., art::FAINT, line.label.clone()))
            .child(match line.long {
                true => lettering(value, 6., art::GREEN)
                    .h(px(3. * LINE * SCALE))
                    .whitespace_normal()
                    .child(line.value.clone()),
                false => text(value, 6., art::GREEN, line.value.clone()),
            })
    }
}

impl Render for Info {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let shown = &self.shown;
        let lines = shown.lines.iter().enumerate();
        let stars = (0..5).map(|star| {
            let color = if star < shown.stars {
                art::GOLD
            } else {
                art::DIM
            };
            place((LEFT + 13. * f32::from(star), HEIGHT - 20., 12., 10.))
                .child(art::icon(art::STAR, color))
        });
        let stars: Vec<_> = stars.collect();
        frame(t!("info-title"), (WIDTH, HEIGHT), &self.focus, window)
            .child(place((7., 19., WIDTH - 14., HEIGHT - 44.)).child(art::bevel(false, art::LCD)))
            .children(lines.map(|(at, line)| Self::line(at, line)))
            .when(self.about.id.is_some(), |view| {
                let rating = (12., HEIGHT - 21., 50., 13.);
                view.child(text(rating, 6., art::BRIGHT, t!("info-rating")))
                    .children(stars)
                    .when(shown.inherited, |view| {
                        let area = (LEFT + 70., HEIGHT - 21., 90., 13.);
                        view.child(text(area, 6., art::BRIGHT, t!("info-album-rating")))
                    })
            })
    }
}

impl Player {
    /// The selected track of the window in front, or else what plays.
    fn chosen(&self, library_first: bool, cx: &App) -> Option<About> {
        let in_library = || {
            let library = self.library?.entity(cx).ok()?;
            library.read(cx).about()
        };
        let in_player = || self.playlist_choice().or_else(|| self.playing());
        match library_first {
            true => in_library().or_else(in_player),
            false => in_player().or_else(in_library),
        }
    }

    fn playing(&self) -> Option<About> {
        let state = &self.state;
        Some(About {
            id: state.track_id,
            uri: state.uri.clone()?,
            name: state.name.clone().unwrap_or_default(),
            artist: state.art.clone().unwrap_or_default(),
            album: state.alb.clone().unwrap_or_default(),
            secs: state.duration_secs.unwrap_or(0),
        })
    }

    pub fn show_info(&mut self, library_first: bool, cx: &mut Context<Self>) {
        let Some(about) = self.chosen(library_first, cx) else {
            return self.say("Select a track first", cx);
        };
        if let Some(open) = self.info.window {
            let about = about.clone();
            let _ = open.update(cx, |info, _, cx| info.show(about, cx));
        }
        let services = Arc::clone(&self.services);
        self.open_side(
            |this| &mut this.info,
            (t!("info-title").into(), WIDTH, HEIGHT),
            move |window, cx| Info::new(services, about, window, cx),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        menus::GetInfo,
        player::tests::{silence, Rig},
    };
    use gpui::WindowHandle;

    fn value(rig: &mut Rig, window: WindowHandle<Info>, label: &str) -> Option<String> {
        rig.cx.run_until_parked();
        let read = |info: &Info, _: &App| {
            let mut lines = info.shown.lines.iter();
            let line = lines.find(|line| line.label == label);
            line.map(|line| line.value.clone())
        };
        rig.cx.update(|cx| window.read_with(cx, read)).unwrap()
    }

    #[track_caller]
    fn until(rig: &mut Rig, window: WindowHandle<Info>, label: &str, wanted: Option<&str>) {
        for _ in 0..800 {
            if value(rig, window, label).as_deref() == wanted {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("{label}: {:?}", value(rig, window, label));
    }

    #[test]
    fn it_tells_about_what_plays_and_follows_changes() {
        let mut rig = Rig::open();
        rig.menu(GetInfo);
        rig.wait_to_say("Select a track first");
        let folder = tempfile::Builder::new().prefix("music").tempdir().unwrap();
        let tags = [
            ("INAM", "Teardrop"),
            ("IART", "Massive Attack"),
            ("IPRD", "Mezzanine"),
            ("IGNR", "Trip Hop"),
        ];
        let file = folder.path().join("a.wav");
        silence(&file, 90, &tags);
        rig.add_music(folder.path());
        rig.wait("music", |player| player.state.track_id.is_some());
        rig.menu(GetInfo);
        rig.wait("the window", |player| player.info.window.is_some());
        let window = rig.read(|player| player.info.window).unwrap();
        rig.at = window.into();
        until(&mut rig, window, "Genre", Some("Trip Hop"));
        until(&mut rig, window, "Time", Some("1:30"));
        until(&mut rig, window, "From", Some("Local file"));
        until(&mut rig, window, "Last played", Some("Never"));
        let shown = value(&mut rig, window, "File").unwrap();
        assert!(shown.ends_with("a.wav"), "{shown}");

        rig.with(|player, _, cx| player.rate(4, cx));
        rig.wait("the stars", |player| player.stars == 4);
        for _ in 0..800 {
            rig.cx.run_until_parked();
            let stars = rig
                .cx
                .update(|cx| window.read_with(cx, |info, _| info.shown.stars));
            if stars.unwrap() == 4 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let stars = rig
            .cx
            .update(|cx| window.read_with(cx, |info, _| info.shown.stars));
        assert_eq!(stars.unwrap(), 4);
        rig.picture("info.png");

        // Another track goes into the same window.
        let about = About {
            id: None,
            uri: "spotify:track:1".into(),
            name: "Angel".into(),
            artist: "Massive Attack".into(),
            album: String::new(),
            secs: 379,
        };
        let show = |info: &mut Info, _: &mut Window, cx: &mut Context<Info>| info.show(about, cx);
        rig.cx.update(|cx| window.update(cx, show)).unwrap();
        until(
            &mut rig,
            window,
            "In library",
            Some("No. Save it to see more"),
        );
        until(&mut rig, window, "Album", None);
    }

    #[test]
    fn it_never_calls_a_track_of_the_library_missing() {
        let mut about = About {
            id: Some(1),
            uri: "file:///music/a.wav".into(),
            name: "Teardrop".into(),
            artist: String::new(),
            album: String::new(),
            secs: 90,
        };
        language::choose(Some("en"));
        let labels = |about: &About| -> Vec<_> {
            let lines = outside(about).lines;
            lines.into_iter().map(|line| line.label).collect()
        };
        assert_eq!(labels(&about), ["Name", "Time"]);
        about.id = None;
        assert_eq!(labels(&about), ["Name", "Time", "In library", "File"]);
    }

    #[test]
    fn every_reason_to_be_in_the_library_is_named() {
        language::choose(Some("en"));
        let mut from = LibrarySources {
            saved_track: None,
            saved_albums: vec![],
            whole_album: false,
            membership_known: false,
            retained: false,
            local_file: false,
        };
        assert_eq!(sources(&from), "Sync from Spotify to see all");
        from.membership_known = true;
        assert_eq!(sources(&from), "Kept in Retune");
        from.saved_track = Some(true);
        from.saved_albums = vec!["Mezzanine".into()];
        assert_eq!(sources(&from), "Saved in Spotify, Saved album Mezzanine");
    }
}
