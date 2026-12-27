//! How large the windows are, saved for the next start. The file has skin
//! pixels, and is no part of a backup.
use crate::{
    browser,
    lastfm::STRIP_HEIGHT,
    player::{HEIGHT, SCALE},
    playlist::{FEWEST_ROWS, PANEL_HEIGHT, ROWS, ROW_HEIGHT},
};
use gpui::{px, size, Pixels, Size};
use serde_json::{json, Value};
use std::{fs, io, path::Path};

const FILE: &str = "retroamp.json";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub playlist_rows: usize,
    pub library: Size<Pixels>,
}

impl Sizes {
    /// What the last start left. Anything unreadable is as if it were not there.
    /// A playlist as high as the screen allows still has its grip on it.
    pub fn read(folder: &Path, screen: Option<Pixels>) -> Self {
        let saved = fs::read(folder.join(FILE)).unwrap_or_default();
        let saved: Value = serde_json::from_slice(&saved).unwrap_or_default();
        let others = HEIGHT + STRIP_HEIGHT + PANEL_HEIGHT - ROWS as f32 * ROW_HEIGHT;
        let most = screen.map_or(usize::MAX, |screen| {
            ((f32::from(screen) / SCALE - others) / ROW_HEIGHT) as usize
        });
        let rows = saved["playlistRows"].as_u64();
        let rows = rows.map_or(ROWS, |rows| rows as usize);
        let least = browser::least();
        let length = |name: &str, least: Pixels| {
            let saved = saved["library"][name].as_f64();
            saved.map_or(least, |saved| px(saved as f32 * SCALE).max(least))
        };
        Self {
            playlist_rows: rows.min(most).max(FEWEST_ROWS),
            library: size(length("width", least.width), length("height", least.height)),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        let library = json!({
            "width": f32::from(self.library.width) / SCALE,
            "height": f32::from(self.library.height) / SCALE,
        });
        let sizes = json!({ "playlistRows": self.playlist_rows, "library": library });
        fs::write(folder.join(FILE), sizes.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(playlist_rows: usize, width: f32, height: f32) -> Sizes {
        let library = size(px(width), px(height));
        Sizes {
            playlist_rows,
            library,
        }
    }

    #[test]
    fn sizes_come_back_as_far_as_they_fit() {
        let folder = tempfile::tempdir().unwrap();
        let read = |screen: f32| Sizes::read(folder.path(), Some(px(screen)));
        assert_eq!(read(2000.), sizes(13, 800., 524.));
        let large = sizes(60, 1902., 1604.);
        large.save(folder.path()).unwrap();
        assert_eq!(read(2000.), large);
        assert_eq!(Sizes::read(folder.path(), None), large);
        // The playlist leaves room for the player and the Last.fm strip. The
        // library finds its room when it opens.
        assert_eq!(read(1020.), sizes(36, 1902., 1604.));
        // Never too small to use, however small the screen or the numbers.
        assert_eq!(read(10.), sizes(4, 1902., 1604.));
        sizes(0, 0., -5.).save(folder.path()).unwrap();
        assert_eq!(read(2000.), sizes(4, 800., 524.));
    }

    #[test]
    fn a_damaged_file_does_not_matter() {
        let folder = tempfile::tempdir().unwrap();
        for text in ["", "{", "[]", "7", r#"{"playlistRows":"many","library":3}"#] {
            fs::write(folder.path().join(FILE), text).unwrap();
            let read = Sizes::read(folder.path(), None);
            assert_eq!(read, sizes(13, 800., 524.), "{text}");
        }
    }
}
