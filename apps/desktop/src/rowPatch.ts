// A hint applies only to this exact pair of immutable snapshots. Weak keys
// on both sides let old arrays go, even if a reader retains the latest one.
const patches = new WeakMap<readonly unknown[], WeakMap<readonly unknown[], number>>()

export function replaceRow<T>(rows: readonly T[], index: number, row: T) {
  if (!Number.isInteger(index) || index < 0 || index >= rows.length) throw new RangeError('Invalid row position')
  const next = rows.slice()
  next[index] = row
  patches.set(next, new WeakMap([[rows, index]]))
  return next
}

export function replacementIndex<T>(previous: readonly T[], next: readonly T[]) {
  return patches.get(next)?.get(previous)
}
