import { plural, t } from '@lingui/core/macro'
import { filledIn, formatCompact, formatNumber, perLanguage } from './formats.ts'
import type { ColumnKey, Selection, Source } from './types.ts'

/** What the library stores as the genre of tracks without one. Only ever shown through `facetLabel`. */
export const UNCATEGORIZED = 'Uncategorized'

/** What every row of the track list says, besides its data. */
const row = perLanguage(() => ({
  localFile: t`Local file`,
  bitrate: filledIn((bitrate) => t`${bitrate} kbps`),
  track: filledIn((name, artist) => t`${name} by ${artist}`),
  include: filledIn((name) => t`Include ${name} in sequential playback`),
  exclude: filledIn((name) => t`Exclude ${name} from sequential playback`),
  includeHint: t`Check to include in sequential playback`,
  excludeHint: t`Uncheck to skip during sequential playback`,
}))

/** The words for each kind of music. */
export const labels = perLanguage(() => ({
  music: {
    row: row(),
    name: t`Music`, icons: '♪', item: 'song' as const, itemName: t`Song`,
    uncategorized: t`No Genre`, uncategorizedHint: t`Tracks without genre metadata`,
    facets: [t`Genre`, t`Artist`, t`Album`],
    all: [
      (count: number) => t`All (${plural(count, { one: '# Genre', other: '# Genres' })})`,
      (count: number) => t`All (${plural(count, { one: '# Artist', other: '# Artists' })})`,
      (count: number) => t`All (${plural(count, { one: '# Album', other: '# Albums' })})`,
    ],
  },
  podcasts: {
    row: row(),
    name: t`Podcasts`, icons: '🎙', item: 'episode' as const, itemName: t`Episode`,
    uncategorized: t`Uncategorized`, uncategorizedHint: t`Tracks without genre metadata`,
    facets: [t`Category`, t`Podcaster`, t`Show`],
    all: [
      (count: number) => t`All (${plural(count, { one: '# Category', other: '# Categories' })})`,
      (count: number) => t`All (${plural(count, { one: '# Podcaster', other: '# Podcasters' })})`,
      (count: number) => t`All (${plural(count, { one: '# Show', other: '# Shows' })})`,
    ],
  },
  audiobooks: {
    row: row(),
    name: t`Audiobooks`, icons: '📖', item: 'chapter' as const, itemName: t`Chapter`,
    uncategorized: t`Uncategorized`, uncategorizedHint: t`Tracks without genre metadata`,
    facets: [t`Category`, t`Author`, t`Book`],
    all: [
      (count: number) => t`All (${plural(count, { one: '# Category', other: '# Categories' })})`,
      (count: number) => t`All (${plural(count, { one: '# Author', other: '# Authors' })})`,
      (count: number) => t`All (${plural(count, { one: '# Book', other: '# Books' })})`,
    ],
  },
} satisfies Record<Source, unknown>))

export type SourceLabels = ReturnType<typeof labels>[Source]

export const facetLabel = (label: Pick<SourceLabels, 'uncategorized'>, facet: keyof Selection, value: string) =>
  facet === 'cat' && value === UNCATEGORIZED ? label.uncategorized : value

/** Once for a list, not in each of its cells. */
export const trackColumnHeadings = (label: SourceLabels): Record<ColumnKey, string> => ({
  disc: t`Disc`, track: '#', name: label.itemName, time: t`Time`, artist: label.facets[1], album: label.facets[2], genre: label.facets[0], rating: t`Rating`, plays: t`Plays`, kind: t`Kind`, bitrate: t`Bit Rate`, lastPlayed: t`Last Played`, added: t`Date Added`, releaseDate: t`Release Date`,
})

/** What Spotify tells about an artist: `Pop · 1.2M followers`. */
export function artistFacts({ genre, followers }: { genre: string | null; followers: number | null }) {
  const count = followers !== null && formatCompact(followers)
  const facts = [genre, count && t({ message: plural(followers!, { one: `${count} follower`, other: `${count} followers` }), comment: '{count} is short, such as 1.2M' })]
  return facts.filter(Boolean).join(' · ') || t`Artist`
}

/** Spotify's word for a release. One that is new to us stays as it is. */
export const albumTypeName = (type: string) => {
  switch (type.toLowerCase()) {
    case 'album': return t({ message: 'Album', comment: 'Kind of release' })
    case 'single': return t({ message: 'Single', comment: 'Kind of release' })
    case 'compilation': return t({ message: 'Compilation', comment: 'Kind of release' })
    default: return type
  }
}

export const albumFacts = (year: string | null | undefined, trackCount: number, durationSecs: number) => {
  const minutes = formatNumber(Math.floor(durationSecs / 60))
  return [year, plural(trackCount, { one: '# track', other: '# tracks' }), t({ message: `${minutes} min`, comment: 'How long an album plays, in minutes' })].filter(Boolean).join(' · ')
}
