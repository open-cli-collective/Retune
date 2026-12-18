//! Lowercase search text in storage order. The caller owns the association
//! with a metadata revision. Listening state is deliberately absent.
use crate::Library;

pub struct SearchIndex {
    text: Box<str>,
    offsets: Box<[u32]>,
}

impl SearchIndex {
    /// Decline the index when its retained buffers would exceed the budget.
    pub fn build(library: &Library, budget: usize) -> Option<Self> {
        let count = library.tracks().len();
        let available = budget.checked_sub((count + 1).checked_mul(size_of::<u32>())?)?;
        let mut text = String::with_capacity(available.min(count.saturating_mul(40)));
        let mut offsets = Vec::with_capacity(count + 1);
        offsets.push(0);
        for track in library.tracks() {
            for field in [&track.name, &track.art, &track.alb, &track.cat] {
                if field.len() >= available - text.len() {
                    return None;
                }
                if field.is_ascii() {
                    let start = text.len();
                    text.push_str(field);
                    text[start..].make_ascii_lowercase();
                } else {
                    text.push_str(&field.to_lowercase());
                }
                // Never allow a substring to span adjacent fields.
                text.push('\0');
                if text.len() > available {
                    return None;
                }
            }
            offsets.push(u32::try_from(text.len()).ok()?);
        }
        Some(Self {
            text: text.into_boxed_str(),
            offsets: offsets.into_boxed_slice(),
        })
    }

    pub fn bytes(&self) -> usize {
        self.text.len() + size_of_val(&*self.offsets)
    }

    /// Query must already be lowercased. Fall back to individual fields for
    /// literal NULs, which are also the boundaries in the packed text.
    pub fn matches(&self, position: usize, query: &str) -> Option<bool> {
        if query.contains('\0') {
            return None;
        }
        let start = *self.offsets.get(position)? as usize;
        let end = *self.offsets.get(position + 1)? as usize;
        Some(self.text[start..end].contains(query))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NewTrack;

    #[test]
    fn packed_text_preserves_unicode_and_boundaries_within_budget() {
        let mut library = Library::new();
        library.add(NewTrack {
            uri: "local:one".into(),
            name: "İSTANBUL".into(),
            art: "ΟΣ".into(),
            alb: "AB".into(),
            cat: "CD".into(),
            ..Default::default()
        });
        let index = SearchIndex::build(&library, 1024).unwrap();
        assert_eq!(index.matches(0, "i\u{307}stan"), Some(true));
        assert_eq!(index.matches(0, "ος"), Some(true));
        assert_eq!(index.matches(0, "bc"), Some(false));
        assert_eq!(index.matches(0, "b\0c"), None);
        assert_eq!(index.matches(1, "ab"), None);
        assert!(SearchIndex::build(&library, index.bytes()).is_some());
        assert!(SearchIndex::build(&library, index.bytes() - 1).is_none());
    }
}
