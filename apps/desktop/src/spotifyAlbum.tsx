import { select } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import type { ReactNode } from 'react'
import { albumFacts, albumTypeName } from './labels.ts'
import { formatTime } from './ui.ts'

export function SpotifyArtwork({ imageUrl, round = false }: { imageUrl: string | null; round?: boolean }) {
  return <span className={`spotify-artwork ${round ? 'round' : ''}`}>{imageUrl ? <img src={imageUrl} alt="" /> : <span aria-hidden="true">♪</span>}</span>
}

export type SpotifyAlbumPresentationData = {
  uri: string
  name: string
  artist: string
  albumType?: string | null
  year?: string | null
  imageUrl?: string | null
  tracks: { uri: string; name: string; trackNo?: number | null; durationSecs?: number; matchState?: 'matched' | 'ambiguous' | 'unmatched' }[]
}

/** Album artwork, metadata, and track rows without playback or membership controls. */
export function SpotifyAlbumPresentation({ album, compact = false, titleAs = 'h2', artistContent, headerMeta, headerActions, renderTrack, trackFooter, onArtwork }: {
  album: SpotifyAlbumPresentationData
  compact?: boolean
  titleAs?: 'h1' | 'h2'
  artistContent?: ReactNode
  headerMeta?: ReactNode
  headerActions?: ReactNode
  renderTrack?: (track: SpotifyAlbumPresentationData['tracks'][number], index: number) => ReactNode
  trackFooter?: ReactNode
  onArtwork?: () => void
}) {
  const { t } = useLingui()
  const { name } = album
  const totalDurationSecs = album.tracks.reduce((total, track) => total + (track.durationSecs ?? 0), 0)
  const title = titleAs === 'h1' ? <h1>{name}</h1> : <h2>{name}</h2>
  return <section className={`spotify-album-presentation${compact ? ' compact' : ''}`} aria-label={t`${name} album preview`}>
    <header className="spotify-page-header album-header">
      {onArtwork
        ? <button type="button" className="spotify-page-art album-art" aria-label={t`Enlarge artwork for ${name}`} onClick={onArtwork}><SpotifyArtwork imageUrl={album.imageUrl ?? null} /></button>
        : <div className="spotify-page-art album-art"><SpotifyArtwork imageUrl={album.imageUrl ?? null} /></div>}
      <div className="spotify-page-copy">
        <div className="spotify-eyebrow"><Trans>ALBUM</Trans>{album.albumType && album.albumType.toLowerCase() !== 'album' && ` · ${albumTypeName(album.albumType).toUpperCase()}`}</div>
        {title}
        {artistContent ?? <p className="spotify-link artist-link">{album.artist}</p>}
        {headerMeta ?? <div className="spotify-page-meta"><span>{albumFacts(album.year, album.tracks.length, totalDurationSecs)}</span></div>}
        {headerActions}
      </div>
    </header>
    <div className="spotify-page-section album-tracks">
      {album.tracks.map((track, index) => renderTrack?.(track, index) ?? <div className="spotify-track-row" key={`${track.uri}-${index}`}><span>{track.trackNo ?? index + 1}</span><span>{track.name}{track.matchState && <small className={`spotify-track-match-state ${track.matchState}`}>{select(track.matchState, { matched: 'matched', ambiguous: 'ambiguous', other: 'unmatched' })}</small>}</span><time>{formatTime(track.durationSecs ?? 0)}</time></div>)}
      {trackFooter}
    </div>
  </section>
}
