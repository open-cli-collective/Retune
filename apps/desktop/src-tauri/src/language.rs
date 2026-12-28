//! The language of the menus, dialogs and window titles, whose texts are in
//! `i18n`, and what a window has to know to choose its own.
use i18n_embed::{fluent::FluentLanguageLoader, unic_langid::LanguageIdentifier, LanguageLoader};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{LazyLock, Mutex},
};
use tauri::{Manager, Runtime, WebviewWindowBuilder};

#[derive(rust_embed::RustEmbed)]
#[folder = "i18n"]
struct Assets;

const ENGLISH: &str = "en";
/// What `language.ts` has, too. English comes last, because it serves everyone.
const LANGUAGES: [&str; 2] = ["de", ENGLISH];

/// The texts in the language that is shown. Use `text!`.
pub(crate) static TEXTS: LazyLock<FluentLanguageLoader> =
    LazyLock::new(|| texts(&Shown::Language(ENGLISH)));

/// A text of the shell, by its name in `i18n`. The compiler checks that it exists.
macro_rules! text {
    ($($name:tt)+) => {
        i18n_embed_fl::fl!($crate::language::TEXTS, $($name)+)
    };
}

#[derive(Debug, PartialEq)]
enum Shown {
    Language(&'static str),
    /// Made from English, to see what is not translated and what gets cut off.
    Pseudo,
}

/// The first language that has texts, as `resolveLanguage` in `language.ts` does it.
fn choose<'a>(tags: impl IntoIterator<Item = &'a str>) -> Shown {
    tags.into_iter()
        .find_map(|tag| {
            if cfg!(debug_assertions) && tag == "en-XA" {
                return Some(Shown::Pseudo);
            }
            let wanted: LanguageIdentifier = tag.parse().ok()?;
            LANGUAGES
                .into_iter()
                .find(|ours| wanted.language == *ours)
                .map(Shown::Language)
        })
        .unwrap_or(Shown::Language(ENGLISH))
}

fn texts(shown: &Shown) -> FluentLanguageLoader {
    let texts = i18n_embed::fluent::fluent_language_loader!();
    load(&texts, shown);
    texts
}

fn identifier(language: &str) -> LanguageIdentifier {
    language.parse().expect("ours are tags")
}

fn load(texts: &FluentLanguageLoader, shown: &Shown) {
    let language: &str = match shown {
        Shown::Language(language) => language,
        Shown::Pseudo => ENGLISH,
    };
    if let Err(error) = texts.load_languages(&Assets, &[identifier(language)]) {
        log::error!("Could not load the texts: {error}");
    }
    // Marks around values are for right-to-left languages, and menus show them.
    texts.set_use_isolating(false);
    let pseudo = *shown == Shown::Pseudo;
    texts.with_bundles_mut(|bundle| {
        bundle.set_transform(pseudo.then_some(disguise));
        let _ = bundle.add_function("PLATFORM", |_, _| std::env::consts::OS.into());
    });
}

fn disguise(text: &str) -> std::borrow::Cow<'_, str> {
    let accented = text.chars().map(|letter| match letter {
        'a' => 'à',
        'c' => 'ç',
        'e' => 'é',
        'i' => 'î',
        'n' => 'ñ',
        'o' => 'ô',
        's' => 'š',
        'u' => 'û',
        'y' => 'ý',
        other => other,
    });
    let longer = "·".repeat(text.chars().count() * 2 / 5);
    format!("[{}{longer}]", accented.collect::<String>()).into()
}

/// Uses the language for the texts of the shell. `chosen` is the setting. Returns
/// whether it is another one than before.
pub(crate) fn show(chosen: Option<&str>) -> bool {
    static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
    let system: Vec<_> = sys_locale::get_locales().collect();
    let shown = choose(chosen.into_iter().chain(system.iter().map(String::as_str)));
    let mut last = SHOWN.lock().expect("language mutex poisoned");
    if last.as_ref() == Some(&shown) {
        return false;
    }
    load(&TEXTS, &shown);
    *last = Some(shown);
    true
}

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
    fn the_first_language_with_texts_is_shown() {
        let german = Shown::Language("de");
        assert_eq!(choose(["de-AT", "en"]), german);
        assert_eq!(choose(["fr", "de-DE", "en"]), german);
        assert_eq!(choose(["en-GB", "de"]), Shown::Language(ENGLISH));
        assert_eq!(choose(["pt-BR", "no tag"]), Shown::Language(ENGLISH));
        assert_eq!(choose([]), Shown::Language(ENGLISH));
        assert_eq!(choose(["en-XA"]) == Shown::Pseudo, cfg!(debug_assertions));
    }

    /// A window names the item, so its catalogs have the same words.
    #[test]
    fn every_language_has_its_texts() {
        for language in LANGUAGES {
            let texts = texts(&Shown::Language(language));
            let catalog = format!(
                "{}/../src/locales/{language}.po",
                env!("CARGO_MANIFEST_DIR")
            );
            let catalog = std::fs::read_to_string(catalog).unwrap();
            let sync = texts.get("menu-sync");
            let entry = format!("msgid \"Sync from Spotify\"\nmsgstr \"{sync}\"");
            assert!(catalog.contains(&entry), "{language}: {sync}");
            let names = |language: &str| {
                texts.with_message_iter(&identifier(language), |all| {
                    all.map(|message| message.id.name.to_owned())
                        .collect::<std::collections::BTreeSet<_>>()
                })
            };
            assert_eq!(names(language), names(ENGLISH), "{language}");
        }
    }

    #[test]
    fn values_and_the_platform_reach_the_texts() {
        let texts = texts(&Shown::Language(ENGLISH));
        let about = i18n_embed_fl::fl!(texts, "about-text", version = "1.2");
        assert_eq!(about, "Retune 1.2\n\nOverlay edits stay local");
        let quit = match std::env::consts::OS {
            "macos" => "Quit Retune",
            "windows" => "&Exit",
            _ => "&Quit",
        };
        assert_eq!(texts.get("menu-quit"), quit);
        load(&texts, &Shown::Pseudo);
        assert_eq!(texts.get("menu-file"), "[Fîlé·]");
    }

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
