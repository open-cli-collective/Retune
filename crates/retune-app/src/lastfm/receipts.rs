//! Local scrobbles can be reported with submitted or corrected metadata.
//! Resolve ties by original ledger order, consuming each receipt at most once.
use super::{
    reconciliation::{AcceptedScrobbleReceipt as Receipt, ExternalScrobble, ScrobbleMetadata},
    review::{normalize_for_match, source_id},
};
use std::collections::{hash_map::Entry, HashMap, VecDeque};

fn key(metadata: &ScrobbleMetadata) -> String {
    source_id(&metadata.artist, &metadata.album, &metadata.track)
}
fn matches(metadata: &ScrobbleMetadata, event: &ExternalScrobble) -> bool {
    let same = |a: &str, b: &str| a == b || normalize_for_match(a) == normalize_for_match(b);
    let candidate = |artist: &str, album: &str, track: &str| {
        same(&metadata.artist, artist)
            && same(&metadata.album, album)
            && same(&metadata.track, track)
    };
    candidate(&event.artist, &event.album, &event.track)
        || event
            .submitted
            .as_ref()
            .is_some_and(|s| candidate(&s.artist, &s.album, &s.track))
}

#[derive(Default)]
struct Aliases(HashMap<String, VecDeque<usize>>);
impl Aliases {
    fn add(&mut self, i: usize, receipt: &Receipt) {
        let corrected = key(&receipt.corrected);
        let submitted = key(&receipt.submitted);
        if submitted != corrected {
            self.0.entry(submitted).or_default().push_back(i);
        }
        self.0.entry(corrected).or_default().push_back(i);
    }
    fn first(&mut self, key: String, taken: &[bool]) -> Option<usize> {
        let candidates = self.0.get_mut(&key)?;
        // An earlier event may have consumed this entry through its other name.
        while candidates.front().is_some_and(|&i| taken[i]) {
            candidates.pop_front();
        }
        candidates.front().copied()
    }
}

enum Candidates {
    Single(usize),
    Shared(Box<Aliases>),
}

pub(super) struct ReceiptMatcher<'a> {
    receipts: &'a [Receipt],
    taken: Vec<bool>,
    by_time: HashMap<u64, Candidates>,
}
impl<'a> ReceiptMatcher<'a> {
    pub(super) fn new(receipts: &'a [Receipt]) -> Self {
        let mut by_time = HashMap::with_capacity(receipts.len());
        for (i, receipt) in receipts.iter().enumerate() {
            match by_time.entry(receipt.timestamp) {
                Entry::Vacant(slot) => {
                    slot.insert(Candidates::Single(i));
                }
                Entry::Occupied(mut slot) => match slot.get_mut() {
                    Candidates::Single(first) => {
                        let mut aliases = Aliases::default();
                        aliases.add(*first, &receipts[*first]);
                        aliases.add(i, receipt);
                        slot.insert(Candidates::Shared(Box::new(aliases)));
                    }
                    Candidates::Shared(aliases) => aliases.add(i, receipt),
                },
            }
        }
        Self {
            receipts,
            taken: vec![false; receipts.len()],
            by_time,
        }
    }
    pub(super) fn take(&mut self, event: &ExternalScrobble) -> Option<&'a Receipt> {
        let i = match self.by_time.get_mut(&event.timestamp)? {
            Candidates::Single(i) => {
                let r = &self.receipts[*i];
                if self.taken[*i] || !(matches(&r.corrected, event) || matches(&r.submitted, event))
                {
                    return None;
                }
                *i
            }
            Candidates::Shared(aliases) => {
                let corrected = aliases.first(
                    source_id(&event.artist, &event.album, &event.track),
                    &self.taken,
                );
                let submitted = event
                    .submitted
                    .as_ref()
                    .and_then(|m| aliases.first(key(m), &self.taken));
                corrected.into_iter().chain(submitted).min()?
            }
        };
        self.taken[i] = true;
        Some(&self.receipts[i])
    }
}

/// Retire exact occurrences in ledger order. A checkpoint discards only
/// earlier plays. Return None when no file replacement is necessary.
pub fn pruned_receipts(
    ledger: &[Receipt],
    consumed: &[Receipt],
    through: Option<u64>,
) -> Option<Vec<Receipt>> {
    let cutoff = through.unwrap_or_default();
    let mut counts = HashMap::new();
    for receipt in consumed.iter().filter(|r| r.timestamp >= cutoff) {
        *counts.entry(receipt).or_insert(0usize) += 1;
    }
    let mut next: Option<Vec<Receipt>> = None;
    for (i, receipt) in ledger.iter().enumerate() {
        let retire = receipt.timestamp < cutoff
            || (!counts.is_empty()
                && counts.get_mut(receipt).is_some_and(|left| {
                    if *left == 0 {
                        return false;
                    }
                    *left -= 1;
                    true
                }));
        if retire {
            next.get_or_insert_with(|| ledger[..i].to_vec());
        } else if let Some(next) = &mut next {
            next.push(receipt.clone());
        }
    }
    next
}

#[test]
fn checkpoint_retains_boundary_and_consumes_only_exact_occurrences() {
    let receipt = |timestamp, track: &str| Receipt {
        timestamp,
        corrected: ScrobbleMetadata {
            track: track.into(),
            ..Default::default()
        },
        submitted: Default::default(),
    };
    let a = receipt(5, "A");
    let b = receipt(5, "a!");
    let old = receipt(4, "old");
    let ledger = [
        a.clone(),
        old.clone(),
        b.clone(),
        a.clone(),
        receipt(6, "x"),
    ];
    let consumed = [old, a.clone(), receipt(6, "X")];
    let result = pruned_receipts(&ledger, &consumed, Some(5)).unwrap();
    assert_eq!(result, [b, a, receipt(6, "x")]);
    assert_eq!(pruned_receipts(&result, &[], Some(5)), None);
    assert_eq!(
        pruned_receipts(&result, &[receipt(7, "missing")], None),
        None
    );
}

#[test]
fn aliases_choose_earliest_receipt_and_consume_both_names_once() {
    let meta = |track: &str| ScrobbleMetadata {
        artist: "Björk".into(),
        album: "Album".into(),
        track: track.into(),
    };
    let receipt = |a, b, timestamp| Receipt {
        corrected: meta(a),
        submitted: meta(b),
        timestamp,
    };
    let ledger = [
        receipt("A", "B", 1),
        receipt("C", "A", 1),
        receipt("A", "B", 1),
        receipt("A", "B", 2),
    ];
    let event = |track: &str, timestamp| ExternalScrobble {
        artist: "BJÖRK!".into(),
        album: "album".into(),
        track: track.into(),
        timestamp,
        submitted: Some(meta("b")),
    };
    let mut matcher = ReceiptMatcher::new(&ledger);
    for (track, timestamp, i) in [("c", 1, 0), ("a", 1, 1), ("b", 2, 3), ("a", 1, 2)] {
        assert!(std::ptr::eq(
            matcher.take(&event(track, timestamp)).unwrap(),
            &ledger[i]
        ));
    }
    assert!(matcher.take(&event("A", 1)).is_none());
    assert!(matcher.take(&event("B", 2)).is_none());
}
