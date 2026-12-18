//! Playback order is a permutation of occurrences, not of recording IDs.
//! Views supply their displayed order so locale-specific sorting stays exact.

/// Yield (original position, item) in display order. Validate the whole order
/// before handing any part of it to a playback backend.
pub fn occurrences<'a, T>(
    items: &'a [T],
    positions: Option<&'a [usize]>,
) -> Result<impl ExactSizeIterator<Item = (usize, &'a T)> + Clone + 'a, &'static str> {
    if let Some(order) = positions {
        if order.len() != items.len() {
            return Err("Playlist order has the wrong length.");
        }
        let mut seen = vec![false; items.len()];
        for &position in order {
            let slot = seen
                .get_mut(position)
                .ok_or("Playlist position out of bounds.")?;
            if std::mem::replace(slot, true) {
                return Err("Repeated playlist position.");
            }
        }
    }
    Ok((0..items.len()).map(move |row| {
        let position = positions.map_or(row, |order| order[row]);
        (position, &items[position])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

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
