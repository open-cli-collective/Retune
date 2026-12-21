//! Candidate references never leave their containing file. A shared file is
//! an object so older array-only readers reject it instead of dropping tracks.
use super::MatchResult;
use serde::{
    de::{
        self,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
    Deserialize, Serialize,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Shared {
    #[serde(rename = "sharedV1")]
    rows: Vec<(usize, MatchResult)>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Records<'a> {
    Inline(Vec<&'a MatchResult>),
    Shared(Shared),
}

impl<'a> Records<'a> {
    pub fn pack(rows: Vec<&'a MatchResult>) -> Self {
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
        if links.is_empty() {
            return Self::Inline(rows);
        }
        let mut rows = rows
            .into_iter()
            .enumerate()
            .map(|(i, row)| (i, row.clone()))
            .collect::<Vec<_>>();
        for (index, owner) in links {
            rows[index].0 = owner;
            rows[index].1.candidates = Default::default();
        }
        Self::Shared(Shared { rows })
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
                let Shared { mut rows } = Shared::deserialize(MapAccessDeserializer::new(map))?;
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
        de.deserialize_any(Reader)
    }
}
