//! Get Info completions scoped to a published metadata revision.
use crate::library::BrowseSnapshot;
use retune_core::model::{Library, SourceId};
use retune_spotify::normalize::UNCATEGORIZED;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MetadataValues {
    pub revision: u64,
    #[serde(rename = "artists")]
    pub arts: Vec<String>,
    #[serde(rename = "albums")]
    pub albs: Vec<String>,
    #[serde(rename = "genres")]
    pub cats: Vec<String>,
    pub source_genres: BTreeMap<SourceId, Vec<String>>,
}

// Lowercase only distinct values. Preserve the old exact-string tie break.
fn sorted(values: HashSet<&str>) -> Vec<String> {
    let mut keyed: Vec<_> = values.into_iter().map(|v| (v.to_lowercase(), v)).collect();
    keyed.sort_unstable();
    keyed.into_iter().map(|(_, v)| v.to_owned()).collect()
}

fn genre(value: &str) -> bool {
    !value.is_empty() && value != UNCATEGORIZED
}

pub fn genre_values(library: &Library) -> Vec<String> {
    sorted(
        library
            .tracks()
            .iter()
            .map(|t| t.cat.as_str())
            .filter(|v| genre(v))
            .collect(),
    )
}

impl BrowseSnapshot {
    /// The caller owns the previous result. None confirms it is still current.
    pub fn metadata_values(&self, known: Option<u64>) -> Option<MetadataValues> {
        if known == Some(self.metadata) {
            return None;
        }
        let mut arts = HashSet::new();
        let mut albs = HashSet::new();
        let mut genres = BTreeMap::<_, HashSet<&str>>::new();
        for t in self.library().tracks() {
            if !t.art.is_empty() {
                arts.insert(t.art.as_str());
            }
            if !t.alb.is_empty() {
                albs.insert(t.alb.as_str());
            }
            if genre(&t.cat) {
                genres.entry(t.source).or_default().insert(&t.cat);
            }
        }
        let cats = sorted(genres.values().flatten().copied().collect());
        let source_genres = genres
            .into_iter()
            .map(|(source, names)| {
                let mut names: Vec<_> = names.into_iter().map(str::to_owned).collect();
                names.sort_unstable();
                (source, names)
            })
            .collect();
        Some(MetadataValues {
            revision: self.metadata,
            arts: sorted(arts),
            albs: sorted(albs),
            cats,
            source_genres,
        })
    }
}
