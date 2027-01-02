import { plural, t } from '@lingui/core/macro'
import { formatNumber } from './formats.ts'
import type { SpotifyResultGroupKey, SpotifyResults } from './types.ts'

export type SpotifySearchTab = 'all' | SpotifyResultGroupKey
export type SpotifySearchGroups = { [K in SpotifyResultGroupKey]: SpotifyResults[K] }
export type SpotifySearchState = {
  query: string
  tab: SpotifySearchTab
  groups: SpotifySearchGroups
  visible: Record<SpotifyResultGroupKey, number>
  loading: ReadonlySet<SpotifyResultGroupKey>
  errors: Partial<Record<SpotifyResultGroupKey, string>>
  generation: number
}
export type SpotifySearchRequest = { group: SpotifyResultGroupKey; offset: number; generation: number }
export type SpotifyMembershipOverrides = Readonly<Record<string, boolean>>

export const spotifyMembership = (providerValue: boolean, uri: string, overrides: SpotifyMembershipOverrides) =>
  overrides[uri] ?? providerValue

export const spotifySearchPendingPageKey = (query: string, offset: number, generation: number) => `${query}:${offset}:${generation}`

const GROUPS: SpotifyResultGroupKey[] = ['artists', 'albums', 'tracks']

export const spotifySearchGroupName = (group: SpotifyResultGroupKey) =>
  group === 'artists' ? t`Artists` : group === 'albums' ? t`Albums` : t`Tracks`

export const spotifySearchVisibleCounts = (tab: SpotifySearchTab): Record<SpotifyResultGroupKey, number> => ({
  artists: tab === 'artists' ? 10 : 5,
  albums: tab === 'albums' ? 10 : 5,
  tracks: tab === 'tracks' ? 10 : 5,
})

type ResultGroup<T> = { items: T[]; total: number; nextOffset: number | null }

function mergeGroup<T extends { id: string } | { uri: string }>(current: ResultGroup<T> | undefined, page: ResultGroup<T>, offset: number): ResultGroup<T> {
  if (current && current.nextOffset !== offset) return current
  const identity = (item: T) => 'id' in item ? item.id : item.uri
  const items = current ? [...current.items] : []
  const seen = new Set(items.map(identity))
  for (const item of page.items) {
    const key = identity(item)
    if (seen.has(key)) continue
    seen.add(key)
    items.push(item)
  }
  return { items, total: page.total, nextOffset: page.nextOffset !== null && page.nextOffset > offset ? page.nextOffset : null }
}

function mergePage(current: SpotifySearchGroups | undefined, page: SpotifyResults, offset: number): SpotifySearchGroups {
  const artists = mergeGroup(current?.artists, page.artists, offset)
  const albums = mergeGroup(current?.albums, page.albums, offset)
  const tracks = mergeGroup(current?.tracks, page.tracks, offset)
  if (current && current.artists === artists && current.albums === albums && current.tracks === tracks) return current
  return { artists, albums, tracks }
}

export const createSpotifySearchState = (query: string): SpotifySearchState => ({
  query,
  tab: 'all',
  groups: {
    artists: { items: [], total: 0, nextOffset: null },
    albums: { items: [], total: 0, nextOffset: null },
    tracks: { items: [], total: 0, nextOffset: null },
  },
  visible: spotifySearchVisibleCounts('all'),
  loading: new Set(),
  errors: {},
  generation: 0,
})

export const resetSpotifySearchQuery = (state: SpotifySearchState, query: string) => ({
  ...createSpotifySearchState(query),
  generation: state.generation + 1,
})

export const replaceSpotifySearchResults = (state: SpotifySearchState, results: SpotifyResults): SpotifySearchState => {
  return { ...state, groups: mergePage(undefined, results, 0), loading: new Set(), errors: {} }
}

export const setSpotifySearchTab = (state: SpotifySearchState, tab: SpotifySearchTab): SpotifySearchState =>
  state.tab === tab
    ? state
    : { ...state, tab, visible: spotifySearchVisibleCounts(tab), loading: new Set(), errors: {}, generation: state.generation + 1 }

export const expandSpotifySearchGroup = (state: SpotifySearchState, group: SpotifyResultGroupKey): { state: SpotifySearchState; request?: SpotifySearchRequest } => {
  if (state.loading.has(group)) return { state }
  const visible = state.visible[group] + 10
  const nextState = { ...state, visible: { ...state.visible, [group]: visible }, errors: { ...state.errors } }
  delete nextState.errors[group]
  const cached = nextState.groups[group]
  if (cached.items.length >= visible || cached.nextOffset === null) return { state: nextState }
  const loading = new Set(nextState.loading)
  loading.add(group)
  return {
    state: { ...nextState, loading },
    request: { group, offset: cached.nextOffset, generation: state.generation },
  }
}

export const retrySpotifySearchGroup = (state: SpotifySearchState, group: SpotifyResultGroupKey): { state: SpotifySearchState; request?: SpotifySearchRequest } => {
  if (state.loading.has(group) || state.groups[group].nextOffset === null) return { state }
  const loading = new Set(state.loading)
  loading.add(group)
  const errors = { ...state.errors }
  delete errors[group]
  return {
    state: { ...state, visible: { ...state.visible, [group]: state.visible[group] + 10 }, loading, errors },
    request: { group, offset: state.groups[group].nextOffset, generation: state.generation },
  }
}

export const receiveSpotifySearchPage = (state: SpotifySearchState, group: SpotifyResultGroupKey, offset: number, page: SpotifyResults, generation: number): SpotifySearchState => {
  if (generation !== state.generation) return state
  const groups = mergePage(state.groups, page, offset)
  const loading = new Set(state.loading)
  loading.delete(group)
  const errors = { ...state.errors }
  for (const key of GROUPS) {
    if (groups[key] !== state.groups[key]) delete errors[key]
  }
  return { ...state, groups, loading, errors }
}

export const failSpotifySearchGroup = (state: SpotifySearchState, group: SpotifyResultGroupKey, error: string, generation: number): SpotifySearchState => {
  if (generation !== state.generation) return state
  const loading = new Set(state.loading)
  loading.delete(group)
  return {
    ...state,
    visible: { ...state.visible, [group]: Math.max(0, state.visible[group] - 10) },
    loading,
    errors: { ...state.errors, [group]: error },
  }
}

export const dismissSpotifySearchGroup = (state: SpotifySearchState, group: SpotifyResultGroupKey): SpotifySearchState => {
  if (!state.errors[group]) return state
  const errors = { ...state.errors }
  delete errors[group]
  return { ...state, errors }
}

export const moreSpotifySearchLabel = (state: SpotifySearchState, group: SpotifyResultGroupKey) => {
  const { items, total, nextOffset } = state.groups[group]
  const remaining = (nextOffset === null ? items.length : Math.max(items.length, total)) - state.visible[group]
  if (remaining <= 0) return undefined
  const more = Math.min(10, remaining)
  return group === 'artists' ? plural(more, { one: 'View # more artist', other: 'View # more artists' })
    : group === 'albums' ? plural(more, { one: 'View # more album', other: 'View # more albums' })
    : plural(more, { one: 'View # more track', other: 'View # more tracks' })
}

export const spotifySearchGroupHeader = (state: SpotifySearchState, group: SpotifyResultGroupKey) => {
  const current = state.groups[group]
  const visible = Math.min(state.visible[group], current.total)
  if (current.nextOffset === null || visible >= current.total) return spotifySearchGroupName(group)
  const shown = formatNumber(visible)
  const total = formatNumber(current.total)
  return `${spotifySearchGroupName(group)} · ${t`${shown} of ${total}`}`
}

export const spotifySearchGroupKeys = GROUPS
