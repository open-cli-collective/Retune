// One projector per ordering. Input snapshots and their rows are immutable.
// Positions preserve the input order of ties, including duplicate records.
export function createOrderedView<T>(compare: (left: T, right: T) => number) {
  let previous: readonly T[] = []
  let order: number[] = []
  return (rows: readonly T[]): T[] => {
    // Only changed rows need comparison. If each still compares equal to its
    // predecessor at the same position, the old permutation is still valid.
    if (previous.length !== rows.length || rows.some((row, i) =>
      row !== previous[i] && compare(row, previous[i]) !== 0)) {
      order = rows.map((_, i) => i).sort((a, b) => compare(rows[a], rows[b]))
    }
    previous = rows
    return order.map(i => rows[i])
  }
}
