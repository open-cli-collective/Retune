import type { LastFmImportDefaults, LastFmImportState } from './types.ts'

/** Share one entry check across refreshes, including events emitted by resume. */
export function createImportEntryStateLoader(
  read: () => Promise<LastFmImportState>,
  resume: (defaults: LastFmImportDefaults) => Promise<LastFmImportState>,
) {
  let checked = false
  let pending: Promise<LastFmImportState> | null = null
  return (): Promise<LastFmImportState> => {
    if (pending) return pending
    if (checked) return read()
    pending = (async () => {
      const state = await read()
      checked = true
      if (state.phase !== 'suspended') return state
      try {
        await resume(state.defaults)
        return await read()
      } catch {
        // Keep the saved suspension and manual recovery action if verification fails.
        return state
      }
    })().finally(() => { pending = null })
    return pending
  }
}
