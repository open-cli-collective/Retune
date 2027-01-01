//! Copy-on-write catalog leaves. A flush reads the same sorted map as before.
//! A concurrent observer copies the leaf it touches, never the full catalog.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Arc,
};

const LIMIT: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct Pages<V>(Vec<Arc<Leaf<V>>>);

#[derive(Clone, Debug)]
struct Leaf<V> {
    floor: String,
    values: BTreeMap<String, V>,
}

impl<V> Default for Pages<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V> Pages<V> {
    // The first floor is the empty string. Later floors are split points.
    fn index(&self, key: &str) -> usize {
        self.0
            .partition_point(|leaf| leaf.floor.as_str() <= key)
            .saturating_sub(1)
    }
    pub(super) fn get(&self, key: &str) -> Option<&V> {
        self.0.get(self.index(key))?.values.get(key)
    }
    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &V)> {
        self.0.iter().flat_map(|leaf| leaf.values.iter())
    }
    pub(super) fn len(&self) -> usize {
        self.0.iter().map(|leaf| leaf.values.len()).sum()
    }
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<V: Clone> Pages<V> {
    pub(super) fn entry(&mut self, key: String) -> Entry<'_, String, V> {
        if self.0.is_empty() {
            self.0.push(Arc::new(Leaf {
                floor: String::new(),
                values: BTreeMap::new(),
            }));
        }
        let mut i = self.index(&key);
        let leaf = &mut Arc::make_mut(&mut self.0[i]).values;
        if leaf.len() == LIMIT && !leaf.contains_key(&key) {
            let pivot = leaf.keys().nth(LIMIT / 2).unwrap().clone();
            let upper = leaf.split_off(&pivot);
            let right = key >= pivot;
            self.0.insert(
                i + 1,
                Arc::new(Leaf {
                    floor: pivot,
                    values: upper,
                }),
            );
            if right {
                i += 1;
            }
        }
        Arc::make_mut(&mut self.0[i]).values.entry(key)
    }
}

impl<V: PartialEq> PartialEq for Pages<V> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}
impl<V: Eq> Eq for Pages<V> {}

impl<V: Serialize> Serialize for Pages<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl<'de, V: Deserialize<'de> + Clone> Deserialize<'de> for Pages<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Rows<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de> + Clone> serde::de::Visitor<'de> for Rows<V> {
            type Value = Pages<V>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a Spotify catalog map")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut rows = Pages::default();
                while let Some((key, value)) = map.next_entry()? {
                    match rows.entry(key) {
                        Entry::Vacant(entry) => {
                            entry.insert(value);
                        }
                        Entry::Occupied(mut entry) => {
                            entry.insert(value);
                        }
                    }
                }
                Ok(rows)
            }
        }
        deserializer.deserialize_map(Rows(std::marker::PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_splits_keep_flat_sorted_json_and_isolate_snapshots() {
        let mut original = BTreeMap::new();
        let mut pages = Pages::default();
        for i in 0..4096 {
            let key = format!("spotify:track:{:04}", i * 7919 % 4096);
            pages.entry(key.clone()).or_insert(i);
            original.insert(key, i);
        }
        for (key, value) in &original {
            assert_eq!(pages.get(key), Some(value));
        }
        let bytes = serde_json::to_vec(&original).unwrap();
        assert_eq!(serde_json::to_vec(&pages).unwrap(), bytes);
        let loaded: Pages<i32> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded, pages);
        let snapshot = pages.clone();
        pages.entry(String::new()).or_insert(-1);
        pages.entry("Ω".into()).or_insert(-2);
        *pages.entry("spotify:track:0000".into()).or_default() = -3;
        assert_eq!(pages.get("spotify:track:0000"), Some(&-3));
        assert_eq!(serde_json::to_vec(&snapshot).unwrap(), bytes);
        assert!(pages.0.iter().all(|page| page.values.len() <= LIMIT));
        assert!(pages.0.iter().any(|page| Arc::strong_count(page) > 1));
        let repeated: Pages<i32> = serde_json::from_str(r#"{"a":1,"a":2}"#).unwrap();
        assert_eq!(repeated.get("a"), Some(&2));
    }
}
