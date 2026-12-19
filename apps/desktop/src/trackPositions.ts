// Local IDs normally occupy a narrow range even when browse order is shuffled.
// Store one-based positions so zero marks a hole. Sparse imports keep a Map.
export function indexPositions(tracks: readonly { id: number }[], min: number, max: number) {
  if (tracks.length && max - min < Math.min(tracks.length * 2, 0xffff_ffff)) {
    const slots = new Uint32Array(max - min + 1)
    for (let i = 0; i < tracks.length; i++) {
      const key = tracks[i].id - min
      if (slots[key]) return
      slots[key] = i + 1
    }
    const positions = {
      get(id: number) {
        const slot = Number.isSafeInteger(id) && slots[id - min]
        return slot ? slot - 1 : undefined
      },
    }
    return positions
  }
  const positions = new Map<number, number>()
  tracks.forEach(({ id }, i) => positions.set(id, i))
  if (positions.size === tracks.length) return positions
}
