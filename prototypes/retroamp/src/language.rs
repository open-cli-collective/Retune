//! The words of the window. `t!("id")` is a text in the language of the user, from
//! `i18n/<language>/retroamp.ftl`, and fails to compile without one in English.
//!
//! Only the thread of the windows words anything. Work on other threads answers
//! with what happened.
use crate::{player::FONT, region::Region};
use chrono::{DateTime, Datelike, Local};
use fluent_bundle::FluentValue;
use gpui::{font, Font, FontFallbacks, SharedString};
use i18n_embed::{fluent::FluentLanguageLoader, LanguageLoader};
use rust_embed::RustEmbed;
use std::{borrow::Cow, cell::RefCell, rc::Rc};
use unic_langid::LanguageIdentifier;

macro_rules! t {
    ($id:literal $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::language::with(|loader| i18n_embed_fl::fl!(loader, $id $(, $name = $value)*))
    };
}
pub(crate) use t;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Language {
    English,
    German,
    French,
    Spanish,
    Italian,
    Japanese,
    Korean,
    /// Made from English, with accents and more letters. It shows what has no
    /// translation, and what is cut off. Not in releases.
    Pseudo,
}

impl Language {
    /// In the order of their own names, as the menu shows them.
    pub fn all() -> &'static [Self] {
        const ALL: &[Language] = &[
            Language::German,
            Language::English,
            Language::Spanish,
            Language::French,
            Language::Italian,
            Language::Japanese,
            Language::Korean,
            Language::Pseudo,
        ];
        match cfg!(debug_assertions) {
            true => ALL,
            false => &ALL[..ALL.len() - 1],
        }
    }

    /// Its tag, as the setting has it, what it calls itself, and the fonts for
    /// letters that `FONT` does not have. Without one the system takes any that has
    /// them, which can be wrong: Chinese and Japanese share letters that look
    /// different.
    fn about(self) -> (&'static str, &'static str, &'static [&'static str]) {
        match self {
            Self::English => ("en", "ENGLISH", &[]),
            Self::German => ("de", "DEUTSCH", &[]),
            Self::French => ("fr", "FRANÇAIS", &[]),
            Self::Spanish => ("es", "ESPAÑOL", &[]),
            Self::Italian => ("it", "ITALIANO", &[]),
            Self::Japanese => (
                "ja",
                "日本語",
                installed(&["Hiragino Sans"], &["Noto Sans CJK JP", "IPAGothic"]),
            ),
            Self::Korean => (
                "ko",
                "한국어",
                installed(
                    &["Apple SD Gothic Neo"],
                    &["Noto Sans CJK KR", "NanumGothic"],
                ),
            ),
            Self::Pseudo => ("en-XA", "PSEUDO (EN-XA)", &[]),
        }
    }

    pub fn tag(self) -> &'static str {
        self.about().0
    }

    pub fn name(self) -> &'static str {
        self.about().1
    }

    fn font(self) -> Font {
        let fonts = self.about().2;
        let fonts: Vec<_> = fonts.iter().map(|font| font.to_string()).collect();
        Font {
            // Without any it is the same font as ever, and found as fast.
            fallbacks: (!fonts.is_empty()).then(|| FontFallbacks::from_fonts(fonts)),
            ..font(FONT)
        }
    }

    /// The one for this tag, such as German for `de-AT`.
    pub fn serving(tag: &str) -> Option<Self> {
        let wanted: LanguageIdentifier = tag.parse().ok()?;
        let all = || Self::all().iter().copied();
        let exactly = all().find(|language| wanted == language.tag());
        exactly.or_else(|| all().find(|language| wanted.language == language.tag()))
    }
}

/// The fonts of this system. A Mac must only be asked for those that every Mac has:
/// it looks for a missing one again with each text, which takes about a second.
fn installed(
    mac: &'static [&'static str],
    others: &'static [&'static str],
) -> &'static [&'static str] {
    match cfg!(target_os = "macos") {
        true => mac,
        false => others,
    }
}

#[derive(RustEmbed)]
#[folder = "i18n/"]
struct Files;

/// What a list repeats in its rows, to look it up only once.
pub struct Often {
    today: SharedString,
    yesterday: SharedString,
    region: Rc<Region>,
    pub no_genre: SharedString,
    pub saved: SharedString,
    unknown: SharedString,
    unknown_artist: SharedString,
    unknown_album: SharedString,
    album: SharedString,
    single: SharedString,
    compilation: SharedString,
    /// Before and after the format.
    kind: (String, String),
}

impl Often {
    fn new() -> Self {
        let kind = t!("kind-of-file", format = "\n");
        let kind = kind.split_once('\n').unwrap_or_default();
        Self {
            kind: (kind.0.into(), kind.1.into()),
            today: t!("today").into(),
            yesterday: t!("yesterday").into(),
            region: region(),
            no_genre: t!("no-genre").into(),
            saved: t!("saved-mark").into(),
            unknown: t!("unknown").into(),
            unknown_artist: t!("unknown-artist").into(),
            unknown_album: t!("unknown-album").into(),
            album: t!("type-album").into(),
            single: t!("type-single").into(),
            compilation: t!("type-compilation").into(),
        }
    }

    pub fn day(&self, at: DateTime<Local>, now: DateTime<Local>) -> SharedString {
        let (date, today) = (at.date_naive(), now.date_naive());
        if date == today {
            return self.today.clone();
        }
        if date.succ_opt() == Some(today) {
            return self.yesterday.clone();
        }
        match date.year() == today.year() {
            true => self.region.day(at).into(),
            false => self.region.month(at).into(),
        }
    }

    /// The name of an artist or album. Retune stores these for files without one.
    pub fn name(&self, name: &str) -> SharedString {
        match name {
            "Unknown Artist" => self.unknown_artist.clone(),
            "Unknown Album" => self.unknown_album.clone(),
            name => name.to_owned().into(),
        }
    }

    /// The same, where a line would be empty without a name.
    pub fn name_or_unknown(&self, name: &str) -> SharedString {
        match name {
            "" => self.unknown.clone(),
            name => self.name(name),
        }
    }

    /// The kind of a track. Retune stores it in English.
    pub fn kind(&self, kind: &str) -> SharedString {
        let Some(format) = kind.strip_suffix(" audio file") else {
            return kind.to_owned().into();
        };
        let (before, after) = &self.kind;
        format!("{before}{format}{after}").into()
    }

    /// What kind of release something is. Spotify has no others.
    pub fn release(&self, kind: &str) -> SharedString {
        match kind.to_ascii_lowercase().as_str() {
            "album" => self.album.clone(),
            "single" => self.single.clone(),
            "compilation" => self.compilation.clone(),
            _ => kind.to_owned().into(),
        }
    }
}

struct Spoken {
    language: Language,
    font: Font,
    region: Rc<Region>,
    loader: FluentLanguageLoader,
    often: Option<Rc<Often>>,
}

thread_local! {
    static SPOKEN: RefCell<Option<Spoken>> = const { RefCell::new(None) };
}

fn load(language: Language, place: &str) -> Spoken {
    let made_up = language == Language::Pseudo;
    let file = if made_up { Language::English } else { language };
    let [english, file] = [Language::English, file].map(|language| {
        let tag = language.tag().parse::<LanguageIdentifier>();
        tag.expect("our own tags are right")
    });
    let loader = FluentLanguageLoader::new("retroamp", english);
    let loaded = loader.load_languages(&Files, &[file]);
    debug_assert!(loaded.is_ok(), "{loaded:?}");
    loader.with_bundles_mut(|bundle| {
        // The font has nothing for the marks around values.
        bundle.set_use_isolating(false);
        bundle.set_formatter(Some(|value, _| match value {
            FluentValue::Number(number) => Some(region().number(number.value.to_string())),
            _ => None,
        }));
        bundle.set_transform(made_up.then_some(pseudo));
    });
    Spoken {
        language,
        font: language.font(),
        region: Rc::new(Region::new(place)),
        loader,
        often: None,
    }
}

/// The chosen language, or else the first one of the system that there is. Says
/// whether that changed anything. Dates and numbers are those of the place that the
/// system names with that language, such as `en-GB`.
pub fn choose(setting: Option<&str>) -> bool {
    let system = system();
    let of_system = || system.iter().find_map(|tag| Language::serving(tag));
    let language = setting.and_then(Language::serving).or_else(of_system);
    let language = language.unwrap_or(Language::English);
    let spoken_there = |tag: &&String| Language::serving(tag) == Some(language);
    let place = system.iter().find(spoken_there);
    let place = place.map_or(language.tag(), String::as_str);
    let known = SPOKEN.with_borrow(|spoken| {
        let spoken = spoken.as_ref();
        spoken.is_some_and(|spoken| spoken.language == language)
    });
    if !known {
        SPOKEN.replace(Some(load(language, place)));
    }
    !known
}

/// Tests say what they speak, wherever they run.
fn system() -> Vec<String> {
    match cfg!(test) {
        true => vec![],
        false => sys_locale::get_locales().collect(),
    }
}

#[cfg(test)]
pub fn chosen() -> Option<Language> {
    SPOKEN.with_borrow(|spoken| spoken.as_ref().map(|spoken| spoken.language))
}

pub fn with<T>(word: impl FnOnce(&FluentLanguageLoader) -> T) -> T {
    let chosen = SPOKEN.with_borrow(Option::is_some);
    debug_assert!(chosen, "words on a thread without windows");
    if !chosen {
        choose(None);
    }
    SPOKEN.with_borrow(|spoken| {
        let spoken = spoken.as_ref().expect("a language was just chosen");
        word(&spoken.loader)
    })
}

pub fn region() -> Rc<Region> {
    let known = SPOKEN.with_borrow(|spoken| spoken.as_ref().map(|to| Rc::clone(&to.region)));
    known.unwrap_or_else(|| Rc::new(Region::new(Language::English.tag())))
}

/// What everything is written in. Each window sets it once, for all of its text.
pub fn letters() -> Font {
    let known = SPOKEN.with_borrow(|spoken| spoken.as_ref().map(|to| to.font.clone()));
    known.unwrap_or_else(|| font(FONT))
}

pub fn often() -> Rc<Often> {
    let known = SPOKEN.with_borrow(|spoken| spoken.as_ref()?.often.clone());
    known.unwrap_or_else(|| {
        let often = Rc::new(Often::new());
        SPOKEN.with_borrow_mut(|spoken| {
            if let Some(spoken) = spoken {
                spoken.often = Some(Rc::clone(&often));
            }
        });
        often
    })
}

fn accented(letter: char) -> char {
    const PLAIN: &str = "aceginorsuyzACEGINORSUYZ";
    const ACCENTED: &str = "âçéĝîñöřšûýžÅÇÉĜÎÑÖŘŠÛÝŽ";
    let at = PLAIN.chars().position(|plain| plain == letter);
    at.and_then(|at| ACCENTED.chars().nth(at)).unwrap_or(letter)
}

/// `Settings` becomes `[Šéttîñĝš····]`.
fn pseudo(text: &str) -> Cow<'_, str> {
    let words = text.trim();
    if !words.contains(char::is_alphabetic) {
        return text.into();
    }
    let letters: String = words.chars().map(accented).collect();
    let more = "·".repeat((words.chars().count() * 2).div_ceil(5));
    text.replacen(words, &format!("[{letters}{more}]"), 1)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::label::letters_in;
    use chrono::{TimeDelta, TimeZone};
    use fluent_syntax::{ast, parser};
    use std::collections::{BTreeMap, BTreeSet};

    /// The file of every language that has one of its own.
    fn files() -> impl Iterator<Item = (&'static str, BTreeMap<String, Text>)> {
        let own = Language::all().iter();
        let own = own.filter(|&&language| language != Language::Pseudo);
        own.map(|language| (language.tag(), texts(language.tag())))
    }

    struct Text {
        /// Each way to say it, without its values.
        said: Vec<String>,
        values: BTreeSet<String>,
        /// How many letters there is room for.
        most: Option<usize>,
    }

    /// All ways to say a pattern, and the values in it.
    fn ways(
        pattern: &ast::Pattern<String>,
        all: &BTreeMap<String, ast::Pattern<String>>,
        values: &mut BTreeSet<String>,
    ) -> Vec<String> {
        use ast::{Expression, InlineExpression as Inline, PatternElement};
        let mut said = vec![String::new()];
        for element in &pattern.elements {
            let next = match element {
                PatternElement::TextElement { value } => vec![value.clone()],
                PatternElement::Placeable { expression } => {
                    let (Expression::Inline(value)
                    | Expression::Select {
                        selector: value, ..
                    }) = expression;
                    if let Inline::VariableReference { id } = value {
                        values.insert(id.name.clone());
                    }
                    match (expression, value) {
                        (Expression::Select { variants, .. }, _) => {
                            let variants = variants.iter();
                            let said = variants.map(|variant| ways(&variant.value, all, values));
                            said.flatten().collect()
                        }
                        (_, Inline::MessageReference { id, .. }) => {
                            ways(&all[&id.name], all, values)
                        }
                        (_, Inline::StringLiteral { value }) => vec![value.clone()],
                        _ => vec![String::new()],
                    }
                }
            };
            let both = said.iter();
            let both =
                both.flat_map(|before| next.iter().map(move |after| format!("{before}{after}")));
            said = both.collect();
        }
        said
    }

    fn texts(tag: &str) -> BTreeMap<String, Text> {
        let file = Files::get(&format!("{tag}/retroamp.ftl")).expect("a file");
        let file = String::from_utf8(file.data.into()).unwrap();
        let file = parser::parse(file)
            .map_err(|(_, mistakes)| mistakes)
            .expect(tag);
        let messages: Vec<_> = file
            .body
            .into_iter()
            .filter_map(|entry| match entry {
                ast::Entry::Message(message) => Some(message),
                _ => None,
            })
            .collect();
        let all: BTreeMap<_, _> = messages
            .iter()
            .filter_map(|message| Some((message.id.name.clone(), message.value.clone()?)))
            .collect();
        assert_eq!(all.len(), messages.len(), "each text is there once");
        let text = |message: &ast::Message<String>| {
            let note = message.comment.iter().flat_map(|comment| &comment.content);
            let mut values = BTreeSet::new();
            let text = Text {
                said: ways(&all[&message.id.name], &all, &mut values),
                values,
                most: note
                    .filter_map(|line| line.strip_prefix("Max "))
                    .find_map(|most| most.parse().ok()),
            };
            (message.id.name.clone(), text)
        };
        messages.iter().map(text).collect()
    }

    #[test]
    fn every_language_says_everything_with_the_same_values() {
        let english = texts("en");
        for (tag, there) in files() {
            let names = |texts: &BTreeMap<String, Text>| texts.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(&there), names(&english), "{tag}");
            for (id, text) in &there {
                assert_eq!(text.values, english[id].values, "{tag}: {id}");
                assert!(text
                    .said
                    .iter()
                    .all(|said| !said.is_empty() || !text.values.is_empty()));
            }
        }
    }

    #[test]
    fn no_text_has_more_letters_than_its_place_has_room_for() {
        let english = texts("en");
        let limits = english.values().filter(|text| text.most.is_some());
        assert!(limits.count() > 100, "the notes are read");
        for (tag, there) in files() {
            for (id, text) in there {
                let longest = text
                    .said
                    .iter()
                    .map(|said| letters_in(said).ceil() as usize);
                let longest = longest.max();
                let room = english[&id].most.unwrap_or(usize::MAX);
                assert!(
                    longest <= Some(room),
                    "{tag}: {id} has {longest:?} of {room}"
                );
            }
        }
    }

    #[test]
    fn a_tag_gets_the_nearest_language_or_none() {
        let serving = |tag| Language::serving(tag).map(Language::tag);
        assert_eq!(serving("de"), Some("de"));
        assert_eq!(serving("de-AT"), Some("de"));
        assert_eq!(serving("en-GB"), Some("en"));
        assert_eq!(serving("en-XA"), Some("en-XA"));
        assert_eq!(serving("sv"), None);
        assert_eq!(serving("not a tag"), None);
    }

    #[test]
    fn choosing_the_same_again_changes_nothing() {
        assert!(choose(Some("de-AT")));
        assert!(!choose(Some("de")));
        assert!(
            choose(Some("sv")),
            "the system has none in tests, so English"
        );
        assert!(!choose(None));
        assert_eq!(t!("today"), "Today");
    }

    #[test]
    fn days_are_named_as_people_would() {
        choose(Some("en"));
        let at = |month, day, hour| {
            let time = Local.with_ymd_and_hms(2026, month, day, hour, 0, 0);
            time.unwrap()
        };
        let now = at(3, 2, 1);
        let day = |at| often().day(at, now).to_string();
        assert_eq!(day(at(3, 2, 0)), "Today");
        assert_eq!(day(at(3, 1, 23)), "Yesterday");
        assert_eq!(day(at(1, 9, 12)), "Jan 9");
        let before = now - TimeDelta::days(200);
        assert_eq!(day(before), before.format("%b %Y").to_string());
    }

    #[test]
    fn names_are_translated_only_where_retune_made_them_up() {
        choose(Some("en-XA"));
        let often = often();
        assert_eq!(often.name("Lamb"), "Lamb");
        assert_eq!(often.name(""), "");
        assert_eq!(often.name("Unknown Artist"), t!("unknown-artist"));
        assert_eq!(often.name_or_unknown(""), t!("unknown"));
        assert_eq!(often.release("Single"), t!("type-single"));
        assert_eq!(often.release("Mixtape"), "Mixtape");
        assert_eq!(often.kind("Spotify"), "Spotify");
        assert_eq!(
            often.kind("AAC audio file"),
            t!("kind-of-file", format = "AAC")
        );
    }

    #[test]
    fn the_made_up_language_keeps_values_and_patterns() {
        assert_eq!(pseudo("Settings"), "[Šéttîñĝš····]");
        assert_eq!(pseudo(" tracks"), " [tŕâçkš···]".replace('ŕ', "ř"));
        assert_eq!(pseudo(": "), ": ");
        choose(Some("en-XA"));
        assert_eq!(t!("tracks", count = 1234), "1,234 [třâçkš···]");
        choose(Some("de"));
        assert!(t!("tracks", count = 1234).starts_with("1.234 "));
    }
}
