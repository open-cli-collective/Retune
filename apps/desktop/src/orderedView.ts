import { replaceRow, replacementIndex } from './rowPatch.ts'

// Only a result of the exact input can supply its permutation.
const permutations = new WeakMap<readonly unknown[], { input: readonly unknown[]; positions: number[] }>()
export function displayPositions<T>(input: readonly T[], sorted: readonly T[]) {
  const entry = permutations.get(sorted)
  return entry?.input === input ? entry.positions : undefined
}

// Seed the adaptive sort with similar prefixes together. These buckets are
// hints only: even a collision or a locale with a different alphabet is safe.
export function prefixOrder(rows: readonly string[], desc: boolean) {
  const keys = new Array<string>(rows.length)
  let order = new Array<number>(rows.length)
  let other = new Array<number>(rows.length)
  let width = 0
  for (let i = 0; i < rows.length; i++) {
    order[i] = i
    keys[i] = rows[i].slice(0, 32).toLowerCase()
    width = Math.max(width, keys[i].length)
  }
  const counts = new Uint32Array(256)
  const mask = desc ? 255 : 0
  const bytes = new Uint8Array(rows.length)
  for (let k = width - 1; k >= 0; k--) {
    counts.fill(0)
    for (let i = 0; i < keys.length; i++) {
      // Out-of-range charCodeAt converts to zero and sorts before extensions.
      bytes[i] = keys[i].charCodeAt(k) ^ mask
      counts[bytes[i]]++
    }
    if (counts[bytes[0]] === rows.length) continue
    let offset = 0
    for (let i = 0; i < counts.length; i++) {
      const count = counts[i]
      counts[i] = offset
      offset += count
    }
    for (const i of order) other[counts[bytes[i]]++] = i
    const swap = order
    order = other
    other = swap
  }
  return order
}

// Yield between short stable runs and during merges. Consumers can discard
// unfinished work at any yield without exposing a partial permutation.
export function* prepareOrder<T>(rows: readonly T[], compare: (a: T, b: T) => number) {
  const size = 512
  const n = rows.length
  const Positions = n <= 65536 ? Uint16Array : Uint32Array
  let input = new Positions(n)
  let output = new Positions(n)
  const compareAt = (a: number, b: number) => compare(rows[a], rows[b])
  for (let start = 0; start < n; start += size) {
    const end = Math.min(start + size, n)
    let sorted = true
    for (let i = start; i < end; i++) {
      input[i] = i
      if (sorted && i > start && compareAt(i - 1, i) > 0) sorted = false
    }
    if (!sorted) {
      input.subarray(start, end).sort(compareAt)
    }
    yield
  }
  for (let width = size; width < n; width *= 2) {
    for (let start = 0; start < n; start += 2 * width) {
      const mid = Math.min(start + width, n)
      const end = Math.min(mid + width, n)
      // Canonical library rows often already follow the artist order.
      if (mid === end || compareAt(input[mid - 1], input[mid]) <= 0) {
        output.set(input.subarray(start, end), start)
        yield
        continue
      }
      let left = start
      let right = mid
      for (let i = start; i < end; i++) {
        output[i] = right === end || (left < mid && compareAt(input[left], input[right]) <= 0)
          ? input[left++] : input[right++]
        if ((i + 1) % 1024 === 0) yield
      }
    }
    const swap = output
    output = input
    input = swap
  }
  return input
}

// A library view can revisit several columns. Retain only offsets for the
// latest immutable input, up to eight orders or 1 MiB, whichever comes first.
export function createOrderCache() {
  let entries = new WeakMap<readonly unknown[], Map<string, Uint16Array | Uint32Array>>()
  function store(rows: readonly unknown[], rule: string, positions: Uint16Array | Uint32Array) {
    const limit = Math.min(8, Math.floor(1048576 / positions.byteLength))
    if (!limit) return
    let orders = entries.get(rows)
    if (!orders) {
      orders = new Map()
      entries = new WeakMap([[rows, orders]])
    }
    if (orders.size === limit) orders.delete(orders.keys().next().value!)
    orders.set(rule, positions)
  }
  function read(rows: readonly unknown[], rule: string, build: () => number[]) {
    if (rows.length < 1024) return build()
    const Positions = rows.length <= 65536 ? Uint16Array : Uint32Array
    const orders = entries.get(rows)
    const hit = orders?.get(rule)
    if (orders && hit) {
      orders.delete(rule)
      orders.set(rule, hit)
      // Playback and display registration require a plain JSON array.
      const order = new Array<number>(hit.length)
      for (let i = 0; i < hit.length; i++) order[i] = hit[i]
      return order
    }
    const order = build()
    if (rows.length * Positions.BYTES_PER_ELEMENT <= 1048576) store(rows, rule, new Positions(order))
    return order
  }
  read.store = store
  read.has = (rows: readonly unknown[], rule: string) => entries.get(rows)?.has(rule) ?? false
  return read
}

// One projector per ordering. Input snapshots and their rows are immutable.
// Positions preserve the input order of ties, including duplicate records.
export function createOrderedView<T>(
  compare: (left: T, right: T) => number,
  rebuildOrder?: (rows: readonly T[]) => number[] | undefined,
  reuse?: { cache: ReturnType<typeof createOrderCache>; rule: string },
) {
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
      const build = () => rebuildOrder?.(rows) ?? rows.map((_, i) => i).sort((a, b) => compare(rows[a], rows[b]))
      order = reuse ? reuse.cache(rows, reuse.rule, build) : build()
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
