//! Tells each window its language when it is created, so that the first thing it
//! draws is right and it needs no question for it. Afterwards windows follow the
//! `language` setting. `src/language.ts` reads this.
use serde::{Deserialize, Serialize};
use std::path::Path;
use tauri::{Manager, Runtime, WebviewWindowBuilder};

/// The language that was chosen, for the program that is only the importer.
const LANGUAGE: &str = "RETUNE_LANGUAGE";

#[derive(Serialize)]
struct Languages<'a> {
    chosen: Option<&'a str>,
    /// What the computer prefers, best first.
    system: Vec<String>,
}

impl Languages<'_> {
    fn script(&self) -> String {
        let languages = serde_json::to_string(self).expect("languages are JSON");
        format!("window.__RETUNE_LANGUAGES__ = {languages}")
    }
}

/// `chosen` is the `language` setting.
pub(crate) fn tell<'a, R: Runtime, M: Manager<R>>(
    window: WebviewWindowBuilder<'a, R, M>,
    chosen: Option<&str>,
) -> WebviewWindowBuilder<'a, R, M> {
    let system = sys_locale::get_locales().collect();
    window.initialization_script(Languages { chosen, system }.script())
}

/// The setting, for the window that opens before the data folder is loaded.
pub(crate) fn saved(data_folder: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Settings {
        language: Option<String>,
    }
    let settings = std::fs::read(data_folder.join("settings.json")).ok()?;
    serde_json::from_slice::<Settings>(&settings).ok()?.language
}

/// The setting of the frontend that started this program.
pub(crate) fn passed_on() -> Option<String> {
    std::env::var(LANGUAGE).ok().filter(|tag| !tag.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_gets_the_language_as_data() {
        let languages = Languages {
            chosen: Some("\"</script>"),
            system: vec!["de-AT".into(), "en".into()],
        };
        assert_eq!(
            languages.script(),
            r#"window.__RETUNE_LANGUAGES__ = {"chosen":"\"</script>","system":["de-AT","en"]}"#
        );
    }

    #[test]
    fn the_saved_language_is_optional() {
        let folder = tempfile::tempdir().unwrap();
        let read = |settings: &str| {
            std::fs::write(folder.path().join("settings.json"), settings).unwrap();
            saved(folder.path())
        };
        assert_eq!(read(r#"{"language":"de","zoom":1.0}"#), Some("de".into()));
        assert_eq!(read(r#"{"language":null}"#), None);
        assert_eq!(read("{}"), None);
        assert_eq!(read("not JSON"), None);
        assert_eq!(saved(&folder.path().join("missing")), None);
    }
}
