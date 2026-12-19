//! One source in one metadata revision. Store positions, never track snapshots.
use super::{Facet, Facets, Library, Selection, SourceId};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
struct Column {
    ids: HashMap<Arc<str>, usize>,
    labels: Vec<Arc<str>>,
    display: Vec<usize>,
    rows: Vec<Vec<u32>>,
}

impl Column {
    fn intern(&mut self, name: &str, budget: &mut usize) -> Option<usize> {
        if let Some(&id) = self.ids.get(name) {
            return Some(id);
        }
        // Allow for map and vector capacity, shared label and small group allocation.
        *budget = budget.checked_sub(256)?.checked_sub(name.len())?;
        let id = self.labels.len();
        let label: Arc<str> = name.into();
        self.ids.insert(label.clone(), id);
        self.labels.push(label);
        self.rows.push(Vec::new());
        Some(id)
    }

    fn order(&mut self, categories: bool) -> Vec<usize> {
        let keys: Vec<_> = self.labels.iter().map(|s| s.to_lowercase()).collect();
        self.display = (0..keys.len()).collect();
        let key = |i: usize| {
            (
                categories && self.labels[i].as_ref() != crate::UNCATEGORIZED,
                &keys[i],
                &self.labels[i],
            )
        };
        self.display.sort_unstable_by(|&a, &b| key(a).cmp(&key(b)));
        let mut ranks = vec![0; keys.len()];
        for pair in self.display.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            ranks[b] = ranks[a] + usize::from(keys[a] != keys[b]);
        }
        ranks
    }

    fn visible(&self, mask: Option<&[bool]>) -> Vec<String> {
        self.display
            .iter()
            .copied()
            .filter(|&i| mask.is_none_or(|m| m[i]))
            .map(|i| self.labels[i].to_string())
            .collect()
    }

    fn select(&self, values: &[String]) -> Filter {
        let mut filter = Filter::default();
        if !values.is_empty() {
            filter.mask = vec![false; self.labels.len()];
            for value in values {
                if let Some(&i) = self.ids.get(value.as_str())
                    && !filter.mask[i]
                {
                    filter.mask[i] = true;
                    filter.groups.push(i);
                }
            }
        }
        filter
    }
}

#[derive(Default)]
struct Filter {
    mask: Vec<bool>,
    groups: Vec<usize>,
}

impl Filter {
    fn accepts(&self, id: usize) -> bool {
        self.mask.is_empty() || self.mask[id]
    }
}

// Keep the seven retained offsets per track compact on 64-bit hosts.
// Build checks every narrowing conversion so oversized sources fall back
// to the scan projection without truncating storage positions.
struct Row {
    position: u32,
    cat: u32,
    art: u32,
    alb: u32,
}

/// Reusable sorted groups. The caller must bind the index to a single
/// source and metadata revision, just like the search index.
#[derive(Default)]
pub struct BrowseIndex {
    cats: Column,
    arts: Column,
    albs: Column,
    rows: Vec<Row>,
}

impl BrowseIndex {
    /// Stop before sorting when estimated retained storage exceeds the byte budget.
    pub fn build(library: &Library, source: SourceId, mut budget: usize) -> Option<Self> {
        let mut index = Self::default();
        for (position, t) in library.tracks().iter().enumerate() {
            if t.source == source {
                // A row and three group offsets, allowing for spare vector capacity.
                budget = budget.checked_sub(2 * (size_of::<Row>() + 3 * size_of::<u32>()))?;
                index.rows.push(Row {
                    position: u32::try_from(position).ok()?,
                    cat: u32::try_from(index.cats.intern(&t.cat, &mut budget)?).ok()?,
                    art: u32::try_from(index.arts.intern(&t.art, &mut budget)?).ok()?,
                    alb: u32::try_from(index.albs.intern(&t.alb, &mut budget)?).ok()?,
                });
            }
        }
        index.cats.order(true);
        let artists = index.arts.order(false);
        let albums = index.albs.order(false);
        // Case variants are distinct facet labels but tie in track order.
        let key = |r: &Row| {
            let t = &library.tracks()[r.position as usize];
            (
                artists[r.art as usize],
                albums[r.alb as usize],
                t.disc_no.unwrap_or(1),
                t.track_no.is_none(),
                t.track_no,
            )
        };
        index.rows.sort_by_cached_key(key);
        for (i, r) in index.rows.iter().enumerate() {
            let i = u32::try_from(i).ok()?;
            index.cats.rows[r.cat as usize].push(i);
            index.arts.rows[r.art as usize].push(i);
            index.albs.rows[r.alb as usize].push(i);
        }
        Some(index)
    }

    /// Map a row in the complete, unfiltered source to its storage position.
    pub fn storage_position(&self, row: usize) -> Option<usize> {
        self.rows.get(row).map(|row| row.position as usize)
    }

    pub fn source_len(&self) -> usize {
        self.rows.len()
    }

    /// Validate directly against the source and the selected parent groups.
    /// An existing title outside those groups is still a stale selection.
    pub fn missing_facet(&self, sel: &Selection) -> Option<Facet> {
        if sel
            .cat()
            .iter()
            .any(|v| !self.cats.ids.contains_key(v.as_str()))
        {
            return Some(Facet::Category);
        }
        if sel.art().is_empty() && sel.alb().is_empty() {
            return None;
        }
        let cats = self.cats.select(sel.cat());
        for value in sel.art() {
            let Some(&id) = self.arts.ids.get(value.as_str()) else {
                return Some(Facet::Artist);
            };
            if !sel.cat().is_empty()
                && !self.arts.rows[id]
                    .iter()
                    .any(|&i| cats.accepts(self.rows[i as usize].cat as usize))
            {
                return Some(Facet::Artist);
            }
        }
        if sel.alb().is_empty() {
            return None;
        }
        let arts = self.arts.select(sel.art());
        for value in sel.alb() {
            let Some(&id) = self.albs.ids.get(value.as_str()) else {
                return Some(Facet::Album);
            };
            if (!sel.cat().is_empty() || !sel.art().is_empty())
                && !self.albs.rows[id].iter().any(|&i| {
                    let row = &self.rows[i as usize];
                    cats.accepts(row.cat as usize) && arts.accepts(row.art as usize)
                })
            {
                return Some(Facet::Album);
            }
        }
        None
    }

    /// Each column depends only on broader selections. Visit groups in
    /// selection order and apply text filtering only to the final rows.
    pub fn project(
        &self,
        sel: &Selection,
        matches: impl Fn(usize) -> bool,
    ) -> (Facets, Vec<usize>) {
        self.project_columns(sel, matches, false)
    }

    /// With a complete source already available, leave unchanged columns
    /// empty. Categories are stable, artists depend on category selection
    /// and albums depend on category or artist selection.
    pub fn project_delta(
        &self,
        sel: &Selection,
        matches: impl Fn(usize) -> bool,
    ) -> (Facets, Vec<usize>) {
        self.project_columns(sel, matches, true)
    }

    fn project_columns(
        &self,
        sel: &Selection,
        matches: impl Fn(usize) -> bool,
        delta: bool,
    ) -> (Facets, Vec<usize>) {
        let cats = self.cats.select(sel.cat());
        let arts = self.arts.select(sel.art());
        let albs = self.albs.select(sel.alb());
        let all_artists = sel.cat().is_empty();
        let all_albums = all_artists && sel.art().is_empty();
        let mut visible_art = vec![
            false;
            if all_artists {
                0
            } else {
                self.arts.labels.len()
            }
        ];
        let mut visible_alb = vec![
            false;
            if all_albums {
                0
            } else {
                self.albs.labels.len()
            }
        ];
        let mut positions = Vec::new();
        let mut emit = |r: &Row| {
            if matches(r.position as usize) {
                positions.push(r.position as usize);
            }
        };
        for &cat in &cats.groups {
            for &i in &self.cats.rows[cat] {
                let r = &self.rows[i as usize];
                visible_art[r.art as usize] = true;
                if sel.art().is_empty() {
                    visible_alb[r.alb as usize] = true;
                    if sel.alb().is_empty() {
                        emit(r);
                    }
                }
            }
        }
        for &art in &arts.groups {
            for &i in &self.arts.rows[art] {
                let r = &self.rows[i as usize];
                if cats.accepts(r.cat as usize) {
                    visible_alb[r.alb as usize] = true;
                    if sel.alb().is_empty() {
                        emit(r);
                    }
                }
            }
        }
        for alb in albs.groups {
            for &i in &self.albs.rows[alb] {
                let r = &self.rows[i as usize];
                if cats.accepts(r.cat as usize) && arts.accepts(r.art as usize) {
                    emit(r);
                }
            }
        }
        if all_albums && sel.alb().is_empty() {
            self.rows.iter().for_each(emit);
        }
        (
            Facets {
                cats: if delta {
                    Vec::new()
                } else {
                    self.cats.visible(None)
                },
                arts: if delta && all_artists {
                    Vec::new()
                } else {
                    self.arts.visible((!all_artists).then_some(&visible_art))
                },
                albs: if delta && all_albums {
                    Vec::new()
                } else {
                    self.albs.visible((!all_albums).then_some(&visible_alb))
                },
            },
            positions,
        )
    }
}
