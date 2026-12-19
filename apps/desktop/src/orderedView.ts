import { replaceRow, replacementIndex } from './rowPatch.ts'

// Only a result of the exact input can supply its permutation.
const permutations = new WeakMap<readonly unknown[], { input: readonly unknown[]; positions: number[] }>()
export function displayPositions<T>(input: readonly T[], sorted: readonly T[]) {
  const entry = permutations.get(sorted)
  return entry?.input === input ? entry.positions : undefined
}

// One projector per ordering. Input snapshots and their rows are immutable.
// Positions preserve the input order of ties, including duplicate records.
export function createOrderedView<T>(compare: (left: T, right: T) => number) {
  let previous: readonly T[] = []
  let order: number[] = []
  let sorted: T[] = []
  return (rows: readonly T[]): T[] => {
    if (rows === previous) return sorted
    let changed: number | undefined
    const hint = replacementIndex(previous, rows)
    let replacement: number | undefined
    let replacements = 0
    let rebuild = previous.length !== rows.length
    if (!rebuild) {
      const end = hint === undefined ? rows.length : hint + 1
      for (let i = hint ?? 0; i < end; i++) {
        if (rows[i] === previous[i]) continue
        replacements++
        replacement = i
        if (compare(rows[i], previous[i]) === 0) continue
        if (changed !== undefined) {
          rebuild = true
          break
        }
        changed = i
      }
    }
    if (rebuild) {
      order = rows.map((_, i) => i).sort((a, b) => compare(rows[a], rows[b]))
    } else if (changed !== undefined) {
      // A single changed key leaves every other pair in sorted order.
      // Break equal keys by source position, just like a fresh stable sort.
      const next = order.slice()
      next.splice(next.indexOf(changed), 1)
      let low = 0
      let high = next.length
      while (low < high) {
        const mid = Math.floor((low + high) / 2)
        const other = next[mid]
        if ((compare(rows[other], rows[changed]) || other - changed) < 0) low = mid + 1
        else high = mid
      }
      next.splice(low, 0, changed)
      order = next
    }
    if (!rebuild && changed === undefined && replacements === 1 && replacement !== undefined) {
      // Preserve the old snapshot without gathering every row in sorted order.
      sorted = replaceRow(sorted, order.indexOf(replacement), rows[replacement])
    } else {
      sorted = order.map(i => rows[i])
    }
    permutations.set(sorted, { input: rows, positions: order })
    previous = rows
    return sorted
  }
}
