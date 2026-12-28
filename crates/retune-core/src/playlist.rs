//! Playback order is a permutation of occurrences, not of recording IDs.
//! Views supply their displayed order so locale-specific sorting stays exact.

/// Yield (original position, item) in display order. Validate the whole order
/// before handing any part of it to a playback backend.
pub fn occurrences<'a, T>(
    items: &'a [T],
    positions: Option<&'a [usize]>,
) -> Result<impl ExactSizeIterator<Item = (usize, &'a T)> + Clone + 'a, &'static str> {
    Ok(self::positions(items.len(), positions)?.map(move |position| (position, &items[position])))
}

/// Validate display order independently of how a playlist stores its URIs.
pub fn positions(
    len: usize,
    positions: Option<&[usize]>,
) -> Result<impl ExactSizeIterator<Item = usize> + Clone + '_, &'static str> {
    if let Some(order) = positions {
        if order.len() != len {
            return Err("Playlist order has the wrong length.");
        }
        let mut seen = vec![false; len];
        for &position in order {
            let slot = seen
                .get_mut(position)
                .ok_or("Playlist position out of bounds.")?;
            if std::mem::replace(slot, true) {
                return Err("Repeated playlist position.");
            }
        }
    }
    Ok((0..len).map(move |row| positions.map_or(row, |order| order[row])))
}

/// Why rows cannot be played.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotPlayable {
    StartOutOfRange,
    NothingEnabled,
}

/// Filter in display order. A direct start keeps exactly the selected
/// occurrence even if disabled. A collection start skips all disabled rows.
/// Returns the playable rows and the adjusted zero-based starting offset.
pub fn retain_playable<T>(
    mut rows: Vec<T>,
    start: Option<usize>,
    mut enabled: impl FnMut(usize, &T) -> bool,
) -> Result<(Vec<T>, usize), NotPlayable> {
    let selected = start.unwrap_or(0);
    if selected >= rows.len() {
        return Err(NotPlayable::StartOutOfRange);
    }
    let mut resolved = 0;
    let mut index = 0;
    rows.retain(|row| {
        let keep = start == Some(index) || enabled(index, row);
        if keep && index < selected {
            resolved += 1;
        }
        index += 1;
        keep
    });
    if rows.is_empty() {
        return Err(NotPlayable::NothingEnabled);
    }
    Ok((rows, resolved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_start_only_overrides_the_selected_occurrence() {
        let plan = |start| retain_playable(vec![1, 2, 1, 1, 3], start, |_, &id| id != 1);
        assert_eq!(plan(Some(2)), Ok((vec![2, 1, 3], 1)));
        assert_eq!(plan(None), Ok((vec![2, 3], 0)));
        assert_eq!(plan(Some(5)), Err(NotPlayable::StartOutOfRange));
        assert_eq!(
            retain_playable(vec![1], None, |_, _| false),
            Err(NotPlayable::NothingEnabled)
        );
    }

    #[test]
    fn duplicates_have_distinct_positions_in_either_order() {
        let tracks = ["B", "A", "B"];
        let canonical = occurrences(&tracks, None).unwrap().collect::<Vec<_>>();
        let sorted = occurrences(&tracks, Some(&[1, 2, 0]))
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(sorted, [canonical[1], canonical[2], canonical[0]]);
        for bad in [&[1, 2][..], &[0, 1, 1], &[0, 1, 3], &[0, 1, usize::MAX]] {
            assert!(occurrences(&tracks, Some(bad)).is_err());
        }
    }
}
