//! Which parts are open and how large they are, saved for the next start. The
//! file has skin pixels, and is no part of a backup.
use crate::{
    browser::{self, columns::Shown, Tab},
    places::{self, Places},
    player::SCALE,
    playlist::{FEWEST_ROWS, ROWS},
};
use gpui::{px, size, Pixels, Size};
use retune_app::api::atomic_write;
use serde_json::{json, Value};
use std::{fs, io, path::Path};

const FILE: &str = "retroamp.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub playlist: bool,
    pub playlist_rows: usize,
    pub lastfm: bool,
    pub library: bool,
    /// Unknown until the library was open once.
    pub tab: Option<Tab>,
    /// Its lists and columns.
    pub shown: Shown,
    pub library_size: Size<Pixels>,
    pub places: Places,
}

impl Layout {
    /// What the last start left. Anything unreadable is as if it were not there.
    /// What does not fit on the screen gets smaller only when it opens.
    pub fn read(folder: &Path) -> Self {
        let saved = fs::read(folder.join(FILE)).unwrap_or_default();
        let saved: Value = serde_json::from_slice(&saved).unwrap_or_default();
        let library = &saved["library"];
        let open = |open: &Value| open.as_bool().unwrap_or(false);
        let rows = saved["playlistRows"].as_u64();
        let rows = rows.map_or(ROWS, |rows| rows as usize);
        let least = browser::least();
        let length = |name: &str, least: Pixels| {
            let saved = library[name].as_f64();
            saved.map_or(least, |saved| px(saved as f32 * SCALE).max(least))
        };
        Self {
            playlist: open(&saved["playlistOpen"]),
            playlist_rows: rows.max(FEWEST_ROWS),
            lastfm: open(&saved["lastfmOpen"]),
            library: open(&library["open"]),
            tab: match library["tab"].as_str() {
                Some("library") => Some(Tab::Library),
                Some("spotify") => Some(Tab::Spotify),
                _ => None,
            },
            shown: Shown::read(&library["lists"], &library["columns"]),
            library_size: size(length("width", least.width), length("height", least.height)),
            places: places::read(&saved["places"]),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        let tab = self.tab.map(|tab| match tab {
            Tab::Library => "library",
            Tab::Spotify => "spotify",
        });
        let (lists, columns) = self.shown.save();
        let layout = json!({
            "playlistOpen": self.playlist,
            "playlistRows": self.playlist_rows,
            "lastfmOpen": self.lastfm,
            "library": {
                "open": self.library,
                "tab": tab,
                "lists": lists,
                "columns": columns,
                "width": f32::from(self.library_size.width) / SCALE,
                "height": f32::from(self.library_size.height) / SCALE,
            },
            "places": places::save(&self.places),
        });
        atomic_write(&folder.join(FILE), layout.to_string().as_bytes(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(playlist_rows: usize, width: f32, height: f32) -> Layout {
        Layout {
            playlist: false,
            playlist_rows,
            lastfm: false,
            library: false,
            tab: None,
            shown: Shown::default(),
            library_size: size(px(width), px(height)),
            places: Places::new(),
        }
    }

    #[test]
    fn what_is_open_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let closed = sizes(13, 800., 524.);
        for open in [
            Layout {
                playlist: true,
                ..closed.clone()
            },
            Layout {
                lastfm: true,
                tab: Some(Tab::Library),
                ..closed.clone()
            },
            Layout {
                library: true,
                tab: Some(Tab::Spotify),
                ..closed.clone()
            },
        ] {
            open.save(folder.path()).unwrap();
            assert_eq!(Layout::read(folder.path()), open);
        }
    }

    #[test]
    fn sizes_come_back_but_never_too_small_to_use() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(Layout::read(folder.path()), sizes(13, 800., 524.));
        let large = sizes(60, 1902., 1604.);
        large.save(folder.path()).unwrap();
        assert_eq!(Layout::read(folder.path()), large);
        sizes(0, 0., -5.).save(folder.path()).unwrap();
        assert_eq!(Layout::read(folder.path()), sizes(4, 800., 524.));
    }

    /// So a save that breaks off leaves the last sizes.
    #[test]
    fn a_save_replaces_the_file_instead_of_writing_into_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE);
        sizes(60, 1902., 1604.).save(folder.path()).unwrap();
        let before = fs::read(&file).unwrap();
        // Shares its content with the file until that is replaced.
        let last = folder.path().join("last");
        fs::hard_link(&file, &last).unwrap();
        let small = sizes(20, 900., 542.);
        small.save(folder.path()).unwrap();
        assert_eq!(Layout::read(folder.path()), small);
        assert_eq!(fs::read(last).unwrap(), before);
        assert!(small.save(&file).is_err(), "that is no folder");
    }

    #[test]
    fn a_damaged_file_does_not_matter() {
        let folder = tempfile::tempdir().unwrap();
        for text in ["", "{", "[]", "7", r#"{"playlistRows":"many","library":3}"#] {
            fs::write(folder.path().join(FILE), text).unwrap();
            let read = Layout::read(folder.path());
            assert_eq!(read, sizes(13, 800., 524.), "{text}");
        }
    }
}
