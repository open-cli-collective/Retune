//! File-local release sharing. The versioned record shape is distinct from
//! legacy checkpoint maps and edit arrays, so old readers cannot silently
//! apply a match with a missing candidate list.
use super::review::model::MatchResult;
use serde::{
    de::{
        self,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
    Deserialize, Serialize,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Shared<T> {
    #[serde(rename = "sharedV1")]
    V1(Vec<(usize, T)>),
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Records<'a> {
    Inline(Vec<&'a MatchResult>),
    Shared(Shared<Cow<'a, MatchResult>>),
}

impl<'a> Records<'a> {
    pub fn pack(rows: Vec<&'a MatchResult>) -> Self {
        Self::pack_if(rows, 1)
    }

    fn pack_if(rows: Vec<&'a MatchResult>, min_links: usize) -> Self {
        let mut owners = HashMap::new();
        let mut links = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if !row
                .candidates
                .first()
                .is_some_and(|c| c.uri.starts_with("spotify:album:"))
            {
                continue;
            }
            let owner = *owners.entry(Arc::as_ptr(&row.candidates)).or_insert(index);
            if owner != index {
                links.push((index, owner));
            }
        }
        if links.len() < min_links {
            return Self::Inline(rows);
        }
        let mut rows = rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| (i, Cow::Borrowed(row)))
            .collect::<Vec<_>>();
        for (index, owner) in links {
            rows[index].0 = owner;
            rows[index].1.to_mut().candidates = Default::default();
        }
        Self::Shared(Shared::V1(rows))
    }
}

pub(super) struct Decoded(pub Vec<MatchResult>);

impl<'de> Deserialize<'de> for Decoded {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> de::Visitor<'de> for Reader {
            type Value = Decoded;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("Last.fm match records")
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Decoded, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(seq)).map(Decoded)
            }
            fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Decoded, A::Error> {
                Shared::deserialize(MapAccessDeserializer::new(map))?.resolve()
            }
        }
        de.deserialize_any(Reader)
    }
}

impl Shared<MatchResult> {
    fn resolve<E: de::Error>(self) -> Result<Decoded, E> {
        let Self::V1(mut rows) = self;
        for index in 0..rows.len() {
            let (before, rest) = rows.split_at_mut(index);
            let (owner, row) = &mut rest[0];
            if *owner == index {
                continue;
            }
            let (_, source) = before
                .get(*owner)
                .filter(|(root, source)| {
                    root == owner
                        && row.candidates.is_empty()
                        && source
                            .candidates
                            .first()
                            .is_some_and(|c| c.uri.starts_with("spotify:album:"))
                })
                .ok_or_else(|| de::Error::custom("Invalid shared Last.fm release"))?;
            row.candidates = source.candidates.clone();
        }
        Ok(Decoded(rows.into_iter().map(|(_, row)| row).collect()))
    }
}

// Checkpoint matches historically use a map keyed by source ID. A shared
// checkpoint uses a single-element tuple so even an empty legacy map remains
// unambiguous. Only omit keys that exactly match their embedded source IDs.
type Matches = BTreeMap<String, MatchResult>;

pub(super) fn serialize<S: serde::Serializer>(
    matches: &Matches,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if matches.len() > 1
        && matches.values().any(|row| {
            row.candidates
                .first()
                .is_some_and(|c| c.uri.starts_with("spotify:album:"))
                && Arc::strong_count(&row.candidates) > 1
        })
        && matches.iter().all(|(id, m)| id == &m.source_id)
    {
        // Preserve the parallel map decoder for mostly independent rows.
        // A sparse 12,012-row checkpoint saved 1.5% but took 58% longer to read.
        if let Records::Shared(shared) =
            Records::pack_if(matches.values().collect(), matches.len().div_ceil(4))
        {
            return (shared,).serialize(serializer);
        }
    }
    matches.serialize(serializer)
}

pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Matches, D::Error> {
    struct Reader;
    impl<'de> de::Visitor<'de> for Reader {
        type Value = Matches;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("Last.fm session matches")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, map: A) -> Result<Matches, A::Error> {
            Matches::deserialize(MapAccessDeserializer::new(map))
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, seq: A) -> Result<Matches, A::Error> {
            let (packed,): (Shared<MatchResult>,) =
                Deserialize::deserialize(SeqAccessDeserializer::new(seq))?;
            let mut matches = Matches::new();
            for row in packed.resolve()?.0 {
                if matches.insert(row.source_id.clone(), row).is_some() {
                    return Err(de::Error::custom("Duplicate Last.fm match"));
                }
            }
            Ok(matches)
        }
    }
    de.deserialize_any(Reader)
}
