//! How large the windows are, saved for the next start. The file has skin
//! pixels, and is no part of a backup.
use crate::{
    browser,
    player::SCALE,
    playlist::{FEWEST_ROWS, ROWS},
};
use gpui::{px, size, Pixels, Size};
use retune_app::api::atomic_write;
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
    /// What does not fit on the screen gets smaller only when it opens.
    pub fn read(folder: &Path) -> Self {
        let saved = fs::read(folder.join(FILE)).unwrap_or_default();
        let saved: Value = serde_json::from_slice(&saved).unwrap_or_default();
        let rows = saved["playlistRows"].as_u64();
        let rows = rows.map_or(ROWS, |rows| rows as usize);
        let least = browser::least();
        let length = |name: &str, least: Pixels| {
            let saved = saved["library"][name].as_f64();
            saved.map_or(least, |saved| px(saved as f32 * SCALE).max(least))
        };
        Self {
            playlist_rows: rows.max(FEWEST_ROWS),
            library: size(length("width", least.width), length("height", least.height)),
        }
    }

    pub fn save(&self, folder: &Path) -> io::Result<()> {
        let library = json!({
            "width": f32::from(self.library.width) / SCALE,
            "height": f32::from(self.library.height) / SCALE,
        });
        let sizes = json!({ "playlistRows": self.playlist_rows, "library": library });
        atomic_write(&folder.join(FILE), sizes.to_string().as_bytes(), None)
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
    fn sizes_come_back_but_never_too_small_to_use() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(Sizes::read(folder.path()), sizes(13, 800., 524.));
        let large = sizes(60, 1902., 1604.);
        large.save(folder.path()).unwrap();
        assert_eq!(Sizes::read(folder.path()), large);
        sizes(0, 0., -5.).save(folder.path()).unwrap();
        assert_eq!(Sizes::read(folder.path()), sizes(4, 800., 524.));
    }

    #[cfg(unix)]
    #[test]
    fn a_save_that_fails_leaves_the_last_sizes() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let allow = |mode| fs::set_permissions(folder.path(), fs::Permissions::from_mode(mode));
        let large = sizes(60, 1902., 1604.);
        large.save(folder.path()).unwrap();
        // The new file cannot take the place of the old one.
        allow(0o500).unwrap();
        let saved = sizes(20, 900., 542.).save(folder.path());
        allow(0o700).unwrap();
        assert!(saved.is_err());
        assert_eq!(Sizes::read(folder.path()), large);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_damaged_file_does_not_matter() {
        let folder = tempfile::tempdir().unwrap();
        for text in ["", "{", "[]", "7", r#"{"playlistRows":"many","library":3}"#] {
            fs::write(folder.path().join(FILE), text).unwrap();
            let read = Sizes::read(folder.path());
            assert_eq!(read, sizes(13, 800., 524.), "{text}");
        }
    }
}
