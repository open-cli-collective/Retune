import { plural } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from 'react'
import type { AlbumPageView, ArtistAlbumsPage, ArtistPageView, PlaybackOrigin, PlaybackTrack, PlaylistSubject, SearchAlbum, SearchArtist, SearchTrack, SpotifyNavEntry, SpotifyResults } from './types.ts'
import { createSpotifySearchState, dismissSpotifySearchGroup, expandSpotifySearchGroup, failSpotifySearchGroup, moreSpotifySearchLabel, receiveSpotifySearchPage, replaceSpotifySearchResults, retrySpotifySearchGroup, setSpotifySearchTab, spotifyMembership, spotifySearchGroupHeader, spotifySearchGroupName, spotifySearchPendingPageKey, type SpotifyMembershipOverrides, type SpotifySearchState } from './spotifySearch.ts'
import { formatDate, formatNumber } from './formats.ts'
import { beginPlaylistDrag } from './playlistDrag.ts'
import { roomFor, beginRequestGeneration, entityRequestGeneration, formatTime, loadCurrentGeneration, mergeByUri, SYNTHETIC_BASE } from './ui.ts'
import { SpotifyAlbumPresentation, SpotifyArtwork, type SpotifyAlbumPresentationData } from './spotifyAlbum.tsx'
import { albumFacts, albumTypeName, artistFacts } from './labels.ts'
import { ArtworkLightbox, ContextMenu, ErrorNotice, RatingStars } from './viewShared.tsx'
import { libraryGateway } from './libraryGateway.ts'
import { spotifyGateway, type SpotifyChange, type SpotifyUpdate, type SpotifyRoute, type SpotifyRouteAction } from './spotifyGateway.ts'

type MembershipUpdate = Exclude<SpotifyUpdate, { kind: 'artist' }>
type SpotifyTab = 'all' | keyof SpotifyResults

function SpotifyAlbumRow({ album, adding, added, onAdd, onRemove, onOpen, onPlaylist, showType = false, searchActions = false, onPlay, playing = false }: {
  album: SearchAlbum
  adding: boolean
  added: boolean
  onAdd: () => void
  onRemove: () => void
  onOpen: () => void
  onPlaylist: (subject: PlaylistSubject) => void
  showType?: boolean
  searchActions?: boolean
  onPlay?: () => void
  playing?: boolean
}) {
  const { t } = useLingui()
  const [menu, setMenu] = useState<{ x: number; y: number }>()
  const progress = adding ? added ? t`Adding…` : t`Removing…` : undefined
  const { name } = album
  const subject: PlaylistSubject = { kind: 'album', label: t`Album · ${name}`, albumUri: album.uri }
  return <div className={`spotify-row${searchActions ? ' spotify-search-row' : ''} playlist-draggable`} aria-current={playing ? 'true' : undefined} onPointerDown={(event) => beginPlaylistDrag(event, () => subject)} onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY }) }}>
    <SpotifyArtwork imageUrl={album.imageUrl} />
    <button type="button" className="spotify-copy spotify-copy-button" onClick={onOpen}><strong>{name}</strong><small>{showType ? [album.year, album.albumType && albumTypeName(album.albumType)].filter(Boolean).join(' · ') : <>{album.artist}{album.year && ` · ${album.year}`}</>}</small></button>
    {searchActions ? <SpotifyResultActions name={name} onPlay={onPlay} playing={playing} adding={adding} added={added} onAdd={onAdd} onRemove={onRemove} onOpen={onOpen} />
      : <button className="spotify-add" {...roomFor(t`+ Add`, t`✓ In Library`)} disabled={adding} title={progress ?? (added ? t`Remove from Library` : t`Add to Library`)} aria-label={progress ? `${progress} ${name}` : added ? t`Remove ${name} from Library` : t`Add ${name} to Library`} onClick={(event) => { event.stopPropagation(); if (added) onRemove(); else onAdd() }} onDoubleClick={(event) => event.stopPropagation()}>{progress ?? (added ? t`✓ In Library` : t`+ Add`)}</button>}
    {menu && <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}><button disabled={adding || added} onClick={() => { setMenu(undefined); onAdd() }}><Trans>Add to Library</Trans></button><button onClick={() => { setMenu(undefined); onPlaylist(subject) }}><Trans>Add to Playlist…</Trans></button></ContextMenu>}
  </div>
}

function SpotifyResultActions({ name, meta = '', onPlay, playing = false, adding = false, added = false, onAdd, onRemove, onOpen }: {
  name: string
  meta?: string
  onPlay?: () => void
  playing?: boolean
  adding?: boolean
  added?: boolean
  onAdd?: () => void
  onRemove?: () => void
  onOpen?: () => void
}) {
  const { t } = useLingui()
  const progress = adding ? added ? t`Adding…` : t`Removing…` : undefined
  return <span className="spotify-result-actions">
    <span className="spotify-result-meta">{meta}</span>
    {onPlay ? <button className="spotify-play-round" type="button" disabled={adding} title={t`Play ${name}`} aria-label={t`Play ${name}`} aria-pressed={playing} onClick={(event) => { event.stopPropagation(); onPlay() }} onDoubleClick={(event) => event.stopPropagation()}>▶</button> : <span className="spotify-result-empty" />}
    {onAdd && onRemove ? <button className="spotify-add" {...roomFor(t`+ Add`, t`✓ Added`)} type="button" disabled={adding} title={progress ?? (added ? t`Remove ${name} from Library` : t`Add ${name} to Library`)} aria-label={progress ? `${progress} ${name}` : added ? t`Remove ${name} from Library` : t`Add ${name} to Library`} onClick={(event) => { event.stopPropagation(); if (added) onRemove(); else onAdd() }} onDoubleClick={(event) => event.stopPropagation()}>{progress ?? (added ? t`✓ Added` : t`+ Add`)}</button> : <span className="spotify-result-empty" />}
    <button className="spotify-result-view" type="button" disabled={!onOpen} title={t`View ${name}`} aria-label={t`View ${name}`} onClick={(event) => { event.stopPropagation(); onOpen?.() }} onDoubleClick={(event) => event.stopPropagation()}><span aria-hidden="true">›</span></button>
  </span>
}

function SpotifyArtistRow({ artist, onOpen }: { artist: SearchArtist; onOpen: () => void }) {
  return <div className="spotify-row spotify-search-row">
    <SpotifyArtwork imageUrl={artist.imageUrl} round />
    <button type="button" className="spotify-copy spotify-copy-button" onClick={onOpen}><strong>{artist.name}</strong><small>{artistFacts(artist)}</small></button>
    <SpotifyResultActions name={artist.name} onOpen={onOpen} />
  </div>
}

function albumPlaybackTracks(page: AlbumPageView): PlaybackTrack[] {
  return page.tracks.map((track, index) => ({
    id: track.trackId ?? SYNTHETIC_BASE + index,
    uri: track.uri,
    name: track.name,
    artist: page.artist,
    album: page.name,
    durationSecs: track.durationSecs,
    enabled: track.enabled,
  }))
}

function searchTrackPlayback(track: SearchTrack, index: number): PlaybackTrack {
  return { id: SYNTHETIC_BASE + index, uri: track.uri, name: track.name, artist: track.artist, album: track.album, durationSecs: track.durationSecs, enabled: true }
}

function SpotifySearchSection({ group, state, onMore, onRetry, onDismiss, children }: { group: keyof SpotifyResults; state: SpotifySearchState; onMore: () => void; onRetry: () => void; onDismiss: () => void; children: ReactNode }) {
  const { t } = useLingui()
  const resultGroup = state.groups[group]
  const loading = state.loading.has(group)
  const error = state.errors[group]
  const more = moreSpotifySearchLabel(state, group)
  return <section aria-busy={loading}>
    <h2>{spotifySearchGroupHeader(state, group)}</h2>
    {children}
    {!resultGroup.items.length && !loading && !error && <p>{group === 'artists' ? t`No artists found.` : group === 'albums' ? t`No albums found.` : t`No tracks found.`}</p>}
    {loading && <p className="spotify-search-loading">{group === 'artists' ? t`Loading artists…` : group === 'albums' ? t`Loading albums…` : t`Loading tracks…`}</p>}
    {error && <ErrorNotice className="spotify-search-error" actions={<button type="button" onClick={onRetry}><Trans>Retry</Trans></button>} onDismiss={onDismiss}><span>{group === 'artists' ? t`Couldn’t load more artists. Cached artists results are unchanged. Try another network or VPN, then retry.`
      : group === 'albums' ? t`Couldn’t load more albums. Cached albums results are unchanged. Try another network or VPN, then retry.`
      : t`Couldn’t load more tracks. Cached tracks results are unchanged. Try another network or VPN, then retry.`}</span></ErrorNotice>}
    {!loading && !error && more && <div className="spotify-search-more"><button type="button" onClick={onMore}>{more}</button></div>}
  </section>
}

/** `label` is the name of a place, such as "Music". */
export function SpotifyPageBack({ label, onBack }: { label: string; onBack: () => void }) {
  return <button className="spotify-page-back" onClick={onBack}><Trans comment="{label} is Music, Podcasts or Audiobooks">‹ Back to {label}</Trans></button>
}

type BackTarget = SpotifyRoute['backTo']

function BackButton({ to, onBack }: { to: BackTarget; onBack: () => void }) {
  const { t } = useLingui()
  return <button className="spotify-page-back" onClick={onBack}>{to === 'library' ? t`‹ Back to library` : to === 'results' ? t`‹ Back to results` : to === 'album' ? t`‹ Back to album` : t`‹ Back to artist`}</button>
}

function SpotifyAlbumPage({ entry, backTo, pending, membershipChanged, membership, playingUri, onBack, onArtist, onAdd, onRemove, onAddTrack, onRemoveTrack, onPlay, onPlaylist, onError }: {
  entry: Extract<SpotifyNavEntry, { kind: 'album' }>
  backTo: BackTarget
  pending: ReadonlyMap<string, boolean>
  membershipChanged: RefObject<((uri: string, update?: MembershipUpdate) => void) | null>
  membership: SpotifyMembershipOverrides
  playingUri: string | null
  onBack: () => void
  onArtist: (id: string) => void
  onAdd: (album: { uri: string; name: string; artist: string }) => Promise<boolean>
  onRemove: (uri: string) => Promise<boolean>
  onAddTrack: (uri: string) => Promise<boolean>
  onRemoveTrack: (uri: string) => Promise<boolean>
  onPlay: (id: number, tracks: readonly PlaybackTrack[]) => void
  onPlaylist: (subject: PlaylistSubject) => void
  onError: (error: string) => void
}) {
  const { t } = useLingui()
  const [loaded, setLoaded] = useState<{ uri: string; status: 'loading' | 'error' | 'ready'; page?: AlbumPageView }>({ uri: entry.uri, status: 'loading' })
  const [artworkExpanded, setArtworkExpanded] = useState(false)
  const [revision, setRevision] = useState(0)
  const [menu, setMenu] = useState<{ x: number; y: number; index: number }>()
  const highlighted = useRef<HTMLDivElement>(null)
  const ratingGenerations = useRef(new Map<string, { current: number }>())
  useLayoutEffect(() => {
    let active = true
    let loadedPage: AlbumPageView | undefined
    const changed = new Set<string>()
    const changedIds = new Set<number>()
    const affected = (view: AlbumPageView) => changed.has(view.uri) || view.tracks.some((track) => changed.has(track.uri) || (track.trackId !== null && changedIds.has(track.trackId)))
    membershipChanged.current = (uri, update) => {
      if (!loadedPage) {
        changed.add(uri)
        if (update?.kind === 'track') {
          const id = update.trackId ?? update.removedId
          if (id !== null) changedIds.add(id)
        }
        return
      }
      if (update?.kind === 'track' && update.trackId !== null) {
        const matches = loadedPage.tracks.filter((track) => track.uri === uri)
        if (matches.every((track) => track.trackId === update.trackId)) {
          const tracks = loadedPage.tracks.map((track) => track.trackId === update.trackId
            ? { ...track, enabled: update.enabled, savedIndividually: track.uri === uri ? update.saved : track.savedIndividually }
            : track)
          if (tracks.some((track, index) => track !== loadedPage?.tracks[index])) {
            loadedPage = { ...loadedPage, tracks }
            setLoaded({ uri: entry.uri, status: 'ready', page: loadedPage })
          }
          return
        }
      }
      const removed = update?.kind === 'track' ? update.removedId : null
      if (loadedPage.uri === uri || loadedPage.tracks.some((track) => track.uri === uri || (removed !== null && track.trackId === removed))) {
        setRevision((current) => current + 1)
      }
    }
    setLoaded({ uri: entry.uri, status: 'loading' })
    spotifyGateway.albumPage(entry.uri)
      .then((view) => {
        if (!active) return
        if (changed.size && affected(view)) {
          setRevision((current) => current + 1)
          return
        }
        changed.clear()
        changedIds.clear()
        loadedPage = view
        setLoaded({ uri: entry.uri, status: 'ready', page: view })
      })
      .catch(() => {
        if (!active) return
        membershipChanged.current = null
        setLoaded({ uri: entry.uri, status: 'error' })
      })
    return () => { active = false; membershipChanged.current = null }
  }, [entry.uri, revision, membershipChanged])
  const page = loaded.uri === entry.uri && loaded.status === 'ready' ? loaded.page : undefined
  useEffect(() => {
    if (page && entry.highlight) highlighted.current?.scrollIntoView({ block: 'center' })
  }, [entry.highlight, page])
  if (loaded.status === 'error') return <div className="spotify-page"><BackButton to={backTo} onBack={onBack} /><ErrorNotice className="spotify-page-error" actions={<button type="button" onClick={() => setRevision((current) => current + 1)}><Trans>Retry</Trans></button>}><strong><Trans>Couldn’t load this Spotify album.</Trans></strong><small><Trans>Your cached library is unchanged. Try another network or VPN, then retry.</Trans></small></ErrorNotice></div>
  if (!page) return <div className="spotify-page"><BackButton to={backTo} onBack={onBack} /><div className="spotify-stub"><Trans>Loading album…</Trans></div></div>
  const tracks = albumPlaybackTracks(page)
  const savedAlbum = spotifyMembership(page.savedAlbum, page.uri, membership)
  const adding = pending.has(page.uri)
  const removing = adding && !savedAlbum
  const refresh = () => setRevision((current) => current + 1)
  const trackIsSavedIndividually = (track: AlbumPageView['tracks'][number]) => spotifyMembership(track.savedIndividually, track.uri, membership)
  const rateAlbum = (stars: number) => void loadCurrentGeneration(entityRequestGeneration(ratingGenerations.current, `album:${page.uri}`), () => libraryGateway.setAlbumRating('music', page.artist, page.name, stars === page.albumRating ? null : stars), refresh, () => onError(t`Couldn’t update the album rating. Your library is unchanged. Try again.`))
  const rateTrack = (id: number, stars: number) => void loadCurrentGeneration(entityRequestGeneration(ratingGenerations.current, `track:${id}`), () => libraryGateway.clickTrackStar(id, stars), refresh, () => onError(t`Couldn’t update the track rating. Your library is unchanged. Try again.`))
  const toggleTrack = (track: AlbumPageView['tracks'][number]) =>
    trackIsSavedIndividually(track) ? onRemoveTrack(track.uri) : onAddTrack(track.uri)
  const { name: albumName } = page
  const dateAdded = page.addedAt === null ? undefined : formatDate(page.addedAt)
  const presentation: SpotifyAlbumPresentationData = {
    uri: page.uri,
    name: page.name,
    artist: page.artist,
    albumType: page.albumType,
    year: page.year,
    imageUrl: page.imageUrl,
    tracks: page.tracks.map((track) => ({ uri: track.uri, name: track.name, trackNo: track.trackNo, durationSecs: track.durationSecs })),
  }
  return <div className="spotify-page">
    <BackButton to={backTo} onBack={onBack} />
    <SpotifyAlbumPresentation
      album={presentation}
      titleAs="h1"
      onArtwork={page.imageUrl ? () => setArtworkExpanded(true) : undefined}
      artistContent={<button className="spotify-link artist-link" onClick={() => onArtist(page.artistId)}>{page.artist}</button>}
      headerMeta={<div className="spotify-page-meta"><RatingStars rating={page.albumRating} explicit onRate={page.contentComplete && !adding ? rateAlbum : undefined} /><span>{albumFacts(page.year, page.tracks.length, page.totalDurationSecs)}</span>{dateAdded && <time><Trans>Date Added: {dateAdded}</Trans></time>}</div>}
      headerActions={<div className="spotify-page-actions">
        <button className="primary" onClick={() => onPlay(tracks[0].id, tracks)} disabled={!tracks.length}><Trans comment="Button: start playback">▶ Play</Trans></button>
        {savedAlbum
          ? <button disabled={adding} onClick={() => void onRemove(page.uri)}>{removing ? t`Removing…` : adding ? t`Adding…` : t`✓ In Library — Remove`}</button>
          : <button disabled={adding} onClick={() => void onAdd({ uri: page.uri, name: page.name, artist: page.artist })}>{removing ? t`Removing…` : adding ? t`Adding…` : t`+ Add to Library`}</button>}
        <button onClick={() => onPlaylist({ kind: 'album', label: t`Album · ${albumName}`, albumUri: page.uri })}><Trans>Add to Playlist…</Trans></button>
      </div>}
      renderTrack={(_presentationTrack, index) => {
        const track = page.tracks[index]
        const { name } = track
        const subject: PlaylistSubject = { kind: 'tracks', label: t`Track · ${name}`, uris: [track.uri] }
        const savedIndividually = trackIsSavedIndividually(track)
        const mutating = pending.has(track.uri)
        const progress = mutating ? savedIndividually ? t`Adding…` : t`Removing…` : undefined
        return <div key={track.uri} ref={track.uri === entry.highlight ? highlighted : undefined} aria-current={playingUri === track.uri ? 'true' : undefined} className={`spotify-track-row playlist-draggable ${track.uri === entry.highlight ? 'highlighted' : ''}`} onDoubleClick={() => onPlay(tracks[index].id, tracks)} onPointerDown={(event) => beginPlaylistDrag(event, () => subject)} onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY, index }) }}>
        <span>{track.trackNo ?? index + 1}</span>
        <span>{name}</span>
        <RatingStars rating={track.rating?.stars ?? null} explicit={track.rating?.explicit} onRate={track.trackId === null ? undefined : (stars) => rateTrack(track.trackId!, stars)} />
        <time>{formatTime(track.durationSecs)}</time>
        <button className="spotify-track-action" draggable={false} title={t`Play ${name}`} aria-label={t`Play ${name}`} onClick={(event) => { event.stopPropagation(); onPlay(tracks[index].id, tracks) }} onDoubleClick={(event) => event.stopPropagation()}>{t({ message: '▶ Play', comment: 'Button: start playback' })}</button>
        <button className="spotify-track-action library" {...roomFor(t`+ Add`, t`✓ Added`)} draggable={false} disabled={mutating} title={progress ?? (savedIndividually ? t`Remove from Library` : t`Add to Library`)} aria-label={progress ? `${progress} ${name}` : savedIndividually ? t`Remove ${name} from Library` : t`Add ${name} to Library`} onClick={(event) => { event.stopPropagation(); void toggleTrack(track) }} onDoubleClick={(event) => event.stopPropagation()}>{progress ?? (savedIndividually ? t`✓ Added` : t`+ Add`)}</button>
        {menu?.index === index && <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}><button disabled={mutating || savedIndividually} onClick={() => { setMenu(undefined); void toggleTrack(track) }}><Trans>Add to Library</Trans></button><button onClick={() => { setMenu(undefined); onPlaylist(subject) }}><Trans>Add to Playlist…</Trans></button></ContextMenu>}
      </div>
      }}
      trackFooter={<p className="spotify-page-hint"><Trans>Double-click a track to preview. Adding the album pulls every track into your local overlay.</Trans></p>}
    />
    {artworkExpanded && <ArtworkLightbox artwork={page.imageUrl} name={page.name} onClose={() => setArtworkExpanded(false)} />}
  </div>
}

function SpotifyArtistPage({ mutateMembership, id, backTo, adding, membership, onBack, onAlbum, onAdd, onRemove, onPlaylist, onError }: {
  id: string
  backTo: BackTarget
  mutateMembership: ReturnType<typeof useMembershipFeedback>['mutateMembership']
  adding: ReadonlyMap<string, boolean>
  membership: SpotifyMembershipOverrides
  onBack: () => void
  onAlbum: (uri: string) => void
  onAdd: (album: { uri: string; name: string; artist: string }) => Promise<boolean>
  onRemove: (uri: string) => Promise<boolean>
  onPlaylist: (subject: PlaylistSubject) => void
  onError: (error: string) => void
}) {
  const { t } = useLingui()
  const [loaded, setLoaded] = useState<
    | { id: string; status: 'loading' }
    | { id: string; status: 'error'; error: string }
    | { id: string; status: 'ready'; page: ArtistPageView }
  >({ id, status: 'loading' })
  const [albums, setAlbums] = useState<{ id: string; page: ArtistAlbumsPage }>({ id, page: { albums: [], nextOffset: 0, total: 0 } })
  const [loadingAlbums, setLoadingAlbums] = useState(true)
  const [albumsError, setAlbumsError] = useState<string>()
  const [follow, setFollow] = useState<{ id: string; status: 'loading' | 'error' | 'ready'; following: boolean }>({ id, status: 'loading', following: false })
  const artistKey = `spotify:artist:${id}`
  const toggling = adding.has(artistKey)
  const artistGeneration = useRef(0)
  const followGeneration = useRef(0)
  const albumsGeneration = useRef(0)
  const loadFollow = useCallback(() => {
    setFollow({ id, status: 'loading', following: false })
    void loadCurrentGeneration(followGeneration,
      () => spotifyGateway.artistFollowing(id),
      (following) => setFollow({ id, status: 'ready', following }),
      () => setFollow({ id, status: 'error', following: false }))
  }, [id])
  const loadArtist = useCallback(() => {
    setLoaded({ id, status: 'loading' })
    void loadCurrentGeneration(artistGeneration,
      () => spotifyGateway.artistPage(id),
      (page) => {
        setLoaded({ id, status: 'ready', page })
        // Requests go out one at a time, so this must not get ahead of the page.
        loadFollow()
      },
      (error) => setLoaded({ id, status: 'error', error: String(error) }))
  }, [id, loadFollow])
  useEffect(() => {
    let active = true
    setAlbums({ id, page: { albums: [], nextOffset: 0, total: 0 } })
    setLoadingAlbums(true)
    setAlbumsError(undefined)
    loadArtist()
    void loadCurrentGeneration(albumsGeneration,
      () => spotifyGateway.artistAlbums(id, 0),
      (next) => {
        if (!active) return
        setAlbums({ id, page: next })
        setLoadingAlbums(false)
      },
      (error) => {
        if (!active) return
        setAlbumsError(String(error))
        setLoadingAlbums(false)
      })
    return () => { active = false; artistGeneration.current += 1; albumsGeneration.current += 1; followGeneration.current += 1 }
  }, [id, loadArtist])
  const artist = loaded.id === id ? loaded : { id, status: 'loading' as const }
  const discography = albums.id === id ? albums.page : { albums: [], nextOffset: 0, total: 0 }
  if (artist.status === 'error') return <div className="spotify-page"><BackButton to={backTo} onBack={onBack} /><ErrorNotice className="spotify-page-error" actions={<button type="button" onClick={loadArtist}><Trans>Retry</Trans></button>}><strong><Trans>Artist details are unavailable.</Trans></strong><small><Trans>Your search results are unchanged. Try another network or VPN, then retry.</Trans></small></ErrorNotice></div>
  if (artist.status !== 'ready' || artist.page.id !== id) return <div className="spotify-page"><BackButton to={backTo} onBack={onBack} /><div className="spotify-stub"><Trans>Loading artist…</Trans></div></div>
  const page = artist.page
  const followState = artistKey in membership ? { status: 'ready', following: membership[artistKey] } : follow.id === id ? follow : { id, status: 'loading' as const, following: false }
  const loadMore = async () => {
    if (discography.nextOffset === null || loadingAlbums) return
    const offset = discography.nextOffset
    setLoadingAlbums(true)
    setAlbumsError(undefined)
    await loadCurrentGeneration(albumsGeneration,
      () => spotifyGateway.artistAlbums(id, offset),
      (incoming) => {
        setAlbums((current) => current.id === id
          ? { id, page: { ...incoming, albums: mergeByUri(current.page.albums, incoming.albums) } }
          : current)
        setLoadingAlbums(false)
      },
      (error) => {
        setAlbumsError(String(error))
        setLoadingAlbums(false)
      })
  }
  const toggleFollow = async () => {
    const following = !followState.following
    await mutateMembership(artistKey, following, () => spotifyGateway.followArtist(page.id, following).catch((error) => {
      onError(t`Couldn’t confirm the artist follow state. Refresh Spotify and try again.`)
      throw error
    }))
  }
  const shown = formatNumber(discography.albums.length)
  const total = formatNumber(discography.total)
  return <div className="spotify-page">
    <BackButton to={backTo} onBack={onBack} />
    <header className="spotify-page-header artist-header">
      <div className="spotify-page-art artist-art"><SpotifyArtwork imageUrl={page.imageUrl} round /></div>
      <div className="spotify-page-copy">
        <div className="spotify-eyebrow"><Trans>ARTIST</Trans></div>
        <h1>{page.name}</h1>
        <div className="spotify-page-meta">{artistFacts(page)}{discography.total ? ` · ${plural(discography.total, { one: '# album or single', other: '# albums and singles' })}` : ''}</div>
        <div className="spotify-page-actions">
          {followState.status === 'error'
            ? <button title={t`Couldn’t read whether you follow this artist.`} onClick={loadFollow}><Trans>Retry follow status</Trans></button>
            : <button disabled={toggling || followState.status === 'loading'} onClick={() => void toggleFollow()}>{followState.status === 'loading' ? t`Checking follow status…` : followState.following ? t`✓ Following` : t`+ Follow`}</button>}
        </div>
      </div>
    </header>
    <section className="spotify-page-section">
      <h2><Trans>Discography</Trans>{discography.total ? ` · ${t`${shown} of ${total}`}` : ''}</h2>
      {discography.albums.map((album) => <SpotifyAlbumRow key={album.uri} album={album} adding={adding.has(album.uri)} added={spotifyMembership(album.inLibrary, album.uri, membership)} onAdd={() => { void onAdd(album) }} onRemove={() => { void onRemove(album.uri) }} onOpen={() => onAlbum(album.uri)} onPlaylist={onPlaylist} showType />)}
      {loadingAlbums && <p><Trans>Loading albums…</Trans></p>}
      {albumsError && <ErrorNotice className="spotify-page-load-more" actions={<button type="button" onClick={() => void loadMore()}><Trans>Retry</Trans></button>} onDismiss={() => setAlbumsError(undefined)}><span><Trans>Couldn’t load more albums. Cached releases are unchanged. Try another network or VPN, then retry.</Trans></span></ErrorNotice>}
      {!loadingAlbums && !albumsError && !discography.albums.length && discography.nextOffset === null && <p><Trans>No albums or singles found.</Trans></p>}
      {!loadingAlbums && !albumsError && discography.nextOffset !== null && <div className="spotify-page-load-more"><button onClick={() => void loadMore()}><Trans>Load more</Trans></button></div>}
    </section>
  </div>
}

// Each transition uses the path visible at the time of the click. Ignore a
// late reply after a newer click, query change, new origin or unmount.
function useSpotifyRoute(query: string, entry: SpotifyNavEntry | undefined, restore: { uri: string; origin: PlaybackOrigin } | undefined, onClose: () => void, onError: (error: string) => void) {
  const { t } = useLingui()
  const root = useMemo<SpotifyRoute | undefined>(() => {
    if (restore?.origin.kind === 'spotify' && restore.origin.navigation.length) return undefined
    return { navigation: entry ? [entry] : [], backTo: entry ? 'library' : 'results', close: false, reveal: null }
  }, [entry, restore])
  const [route, setRoute] = useState(root)
  const generation = useRef(0)
  const failureMessage = t`Retune couldn’t finish something it was doing. Try again. If it keeps happening, check the Bug tab in Preferences.`
  const callbacks = useRef({ onClose, onError, failureMessage })
  useLayoutEffect(() => { callbacks.current = { onClose, onError, failureMessage } })
  const resolve = useCallback((path: SpotifyNavEntry[], action: SpotifyRouteAction) => {
    void loadCurrentGeneration(generation, () => spotifyGateway.route(query, path, action), next => {
      if (next.close) callbacks.current.onClose()
      else setRoute(next)
    }, () => {
      const { onClose, onError, failureMessage } = callbacks.current
      if (action.kind === 'restore') onClose()
      onError(failureMessage)
    })
  }, [query])
  useLayoutEffect(() => {
    setRoute(root)
    if (restore?.origin.kind === 'spotify') resolve(restore.origin.navigation, { kind: 'restore', uri: restore.uri })
    return () => { beginRequestGeneration(generation) }
  }, [root, restore, resolve])
  return { route, cancelRoute: () => beginRequestGeneration(generation), navigate: (action: SpotifyRouteAction) => { if (route) resolve(route.navigation, action) } }
}

type SpotifySearchProps = {
  cancelAlbumRead?: RefObject<(() => void) | null>
  changes?: RefObject<((change: SpotifyChange) => void) | null>
  sessionRevision?: number
  queryReset?: number
  query: string
  searching: boolean
  results: SpotifyResults | null
  searchError?: string
  restore?: { uri: string; origin: PlaybackOrigin }
  navigation?: SpotifyNavEntry
  playingUri: string | null
  onAdd: (album: { uri: string; name: string; artist: string }) => Promise<unknown>
  onAddTrack: (uri: string) => Promise<unknown>
  onRemoveTrack: (uri: string) => Promise<unknown>
  onPlay: (id: number, tracks: readonly PlaybackTrack[], origin?: PlaybackOrigin) => void
  onPlaylist: (subject: PlaylistSubject) => void
  onClose: () => void
  onRetrySearch?: () => void
  onDismissSearch?: () => void
  onError: (error: string) => void
}

const noConfirmedEdits: SpotifyMembershipOverrides = {}

// Keep pending operations above the keyed results, but within the connected browser.
function useMembershipFeedback({ sessionRevision, changes }: SpotifySearchProps) {
  const pending = useRef(new Map<string, boolean>())
  const [adding, setAdding] = useState<ReadonlyMap<string, boolean>>(pending.current)
  const membershipChanged = useRef<((uri: string, update?: MembershipUpdate) => void) | null>(null)
  const [confirmed, setConfirmed] = useState<SpotifyMembershipOverrides>(noConfirmedEdits)
  const membership = useMemo(() => adding.size ? { ...confirmed, ...Object.fromEntries(adding) } : confirmed, [adding, confirmed])
  const received = useRef(new Set<string>())
  const receive = useCallback((change: SpotifyChange) => {
    if (change.sessionRevision !== sessionRevision) return
    const { update } = change
    const key = update.kind === 'artist' ? `spotify:artist:${update.id}` : update.uri
    const saved = update.kind === 'artist' ? update.following : update.saved
    if (pending.current.has(key)) received.current.add(key)
    setConfirmed((current) => ({ ...current, [key]: saved }))
    if (update.kind !== 'artist') membershipChanged.current?.(key, update)
  }, [sessionRevision])
  useLayoutEffect(() => {
    if (!changes) return
    changes.current = receive
    return () => { changes.current = null }
  }, [changes, receive])
  const mutateMembership = async (uri: string, saved: boolean, action: () => Promise<unknown>) => {
    if (pending.current.has(uri)) return false
    pending.current = new Map(pending.current).set(uri, saved)
    setAdding(pending.current)
    try {
      await action()
      // Direct/older hosts can complete without a change event.
      if (!received.current.has(uri)) {
        setConfirmed((current) => ({ ...current, [uri]: saved }))
        membershipChanged.current?.(uri)
      }
      return true
    } catch {
      return false
    } finally {
      pending.current = new Map(pending.current)
      received.current.delete(uri)
      pending.current.delete(uri)
      setAdding(pending.current)
    }
  }
  return { adding, membership, membershipChanged, mutateMembership, setConfirmed }
}

export function SpotifySearch(props: SpotifySearchProps) {
  return <ConnectedSearch key={props.sessionRevision} {...props} />
}

function ConnectedSearch(props: SpotifySearchProps) {
  const active = useRef(true)
  useLayoutEffect(() => {
    active.current = true
    return () => { active.current = false }
  }, [])
  const report = (error: string) => { if (active.current) props.onError(error) }
  const feedback = useMembershipFeedback(props)
  const key = JSON.stringify([props.query, props.navigation ?? null, props.queryReset])
  const { setConfirmed } = feedback
  useLayoutEffect(() => { setConfirmed(noConfirmedEdits) }, [key, props.restore, setConfirmed])
  return <SpotifyResultsView key={key} {...props} onError={report} feedback={feedback} />
}

function SpotifyResultsView({ cancelAlbumRead, query, searching, results, searchError, navigation, restore, playingUri, onAdd, onAddTrack, onRemoveTrack, onPlay, onPlaylist, onClose, onRetrySearch, onDismissSearch, onError, feedback }: SpotifySearchProps & { feedback: ReturnType<typeof useMembershipFeedback> }) {
  const { adding, membership, membershipChanged, mutateMembership } = feedback
  const { t } = useLingui()
  const [searchState, setSearchState] = useState(() => restore?.origin.kind === 'spotify' ? restore.origin.search : createSpotifySearchState(query))
  const searchStateRef = useRef(searchState)
  const [playingAlbum, setPlayingAlbum] = useState<string>()
  const { route, cancelRoute, navigate } = useSpotifyRoute(query, navigation, restore, onClose, onError)
  const nav = route?.navigation ?? []
  const [menu, setMenu] = useState<{ x: number; y: number; track: SpotifyResults['tracks']['items'][number] }>()
  const pendingPages = useRef(new Map<string, Promise<SpotifyResults>>())
  searchStateRef.current = searchState
  useEffect(() => {
    if (!results || restore) return
    setSearchState((current) => replaceSpotifySearchResults(current, results))
  }, [results, restore])
  const requestGroup = (group: keyof SpotifyResults, retry = false) => {
    const current = searchStateRef.current
    const outcome = retry ? retrySpotifySearchGroup(current, group) : expandSpotifySearchGroup(current, group)
    searchStateRef.current = outcome.state
    setSearchState(outcome.state)
    if (!outcome.request) return
    const request = outcome.request
    const key = spotifySearchPendingPageKey(query, request.offset, request.generation)
    let page = pendingPages.current.get(key)
    if (!page) {
      page = spotifyGateway.search(query, request.offset)
        .then((next) => {
          pendingPages.current.delete(key)
          return next
        }, (error) => {
          pendingPages.current.delete(key)
          throw error
        })
      pendingPages.current.set(key, page)
    }
    page.then((next) => setSearchState((state) => receiveSpotifySearchPage(state, request.group, request.offset, next, request.generation)))
      .catch((error) => setSearchState((state) => failSpotifySearchGroup(state, request.group, String(error), request.generation)))
  }
  const failed = (message: string) => (error: unknown): never => { onError(message); throw error }
  const add = (album: { uri: string; name: string; artist: string }) =>
    mutateMembership(album.uri, true, () => onAdd(album).catch(failed(t`Couldn’t confirm adding this album to Retune. Refresh your library and try again.`)))
  const remove = (uri: string) => mutateMembership(uri, false, () =>
    spotifyGateway.removeAlbum(uri).catch((error) => { onError(t`Couldn’t confirm removing this album from Retune. Refresh your library and try again.`); throw error }))
  const addTrack = (uri: string) => mutateMembership(uri, true, () => onAddTrack(uri).catch(failed(t`Couldn’t confirm adding this track to Retune. Refresh your library and try again.`)))
  const removeTrack = (uri: string) => mutateMembership(uri, false, () => onRemoveTrack(uri).catch(failed(t`Couldn’t confirm removing this track from Retune. Refresh your library and try again.`)))
  const playGeneration = useRef(0)
  const cancelRead = useCallback(() => {
    beginRequestGeneration(playGeneration)
    setPlayingAlbum(undefined)
  }, [])
  useLayoutEffect(() => {
    if (cancelAlbumRead) cancelAlbumRead.current = cancelRead
    return () => {
      beginRequestGeneration(playGeneration)
      if (cancelAlbumRead) cancelAlbumRead.current = null
    }
  }, [cancelAlbumRead, cancelRead])
  const play = (id: number, tracks: readonly PlaybackTrack[]) => {
    cancelRead()
    onPlay(id, tracks, { kind: 'spotify', query, navigation: nav, search: { ...searchState, loading: new Set() } })
  }
  const restoredRow = useRef<HTMLDivElement>(null)
  useEffect(() => { restoredRow.current?.scrollIntoView({ block: 'nearest' }) }, [route?.reveal])
  const playAlbum = async (album: SearchAlbum) => {
    const generation = beginRequestGeneration(playGeneration)
    setPlayingAlbum(album.uri)
    try {
      const page = await spotifyGateway.albumPage(album.uri)
      if (generation !== playGeneration.current) return
      const tracks = albumPlaybackTracks(page)
      if (tracks.length) play(tracks[0].id, tracks)
    } catch {
      if (generation === playGeneration.current) onError(t`Couldn’t play this Spotify album. Playback is unchanged. Try again.`)
    } finally {
      if (generation === playGeneration.current) setPlayingAlbum(undefined)
    }
  }
  const open = (entry: SpotifyNavEntry) => navigate({ kind: 'open', entry })
  const pushAlbum = (uri: string, highlight?: string) => open({ kind: 'album', uri, highlight })
  const top = nav.at(-1)
  const back = () => navigate({ kind: 'back' })
  if (!route) return <div className="spotify-stub" aria-busy="true" />
  const { backTo } = route
  if (searching) return <div className="spotify-stub"><Trans>Searching Spotify…</Trans></div>
  if (top?.kind === 'album') return <SpotifyAlbumPage key={top.uri} entry={top} backTo={backTo} pending={adding} membershipChanged={membershipChanged} membership={membership} playingUri={playingUri} onBack={back} onArtist={(id) => open({ kind: 'artist', id })} onAdd={add} onRemove={remove} onAddTrack={addTrack} onRemoveTrack={removeTrack} onPlay={play} onPlaylist={onPlaylist} onError={onError} />
  if (top?.kind === 'artist') return <SpotifyArtistPage mutateMembership={mutateMembership} key={top.id} id={top.id} backTo={backTo} adding={adding} membership={membership} onBack={back} onAlbum={pushAlbum} onAdd={add} onRemove={remove} onPlaylist={onPlaylist} onError={onError} />
  const tab = searchState.tab
  const counts = {
    artists: searchState.groups.artists.total,
    albums: searchState.groups.albums.total,
    tracks: searchState.groups.tracks.total,
  }
  const tabs: { key: SpotifyTab; label: string; count: number }[] = [
    { key: 'all', label: t({ message: 'All', comment: 'Tab: results of every kind' }), count: counts.artists + counts.albums + counts.tracks },
    { key: 'artists', label: spotifySearchGroupName('artists'), count: counts.artists },
    { key: 'albums', label: spotifySearchGroupName('albums'), count: counts.albums },
    { key: 'tracks', label: spotifySearchGroupName('tracks'), count: counts.tracks },
  ]
  return <div className="spotify-results-view">
    {searchError && <ErrorNotice className="spotify-search-error" actions={onRetrySearch ? <button type="button" onClick={onRetrySearch}><Trans>Retry</Trans></button> : undefined} onDismiss={onDismissSearch}><span>{searchError}</span></ErrorNotice>}
    <div className="spotify-tabs" role="tablist" aria-label={t`Spotify result filters`}>
      {tabs.map((item) => <button key={item.key} role="tab" aria-selected={tab === item.key} className={tab === item.key ? 'active' : ''} onClick={() => {
        cancelRoute()
        setSearchState((current) => setSpotifySearchTab(current, item.key))
      }}>{item.label} ({formatNumber(item.count)})</button>)}
      <span><Trans>Spotify · "{query}"</Trans></span>
    </div>
    <div className="spotify-results">
      {(tab === 'all' || tab === 'artists') && <SpotifySearchSection group="artists" state={searchState} onMore={() => requestGroup('artists')} onRetry={() => requestGroup('artists', true)} onDismiss={() => setSearchState((current) => dismissSpotifySearchGroup(current, 'artists'))}>
        {searchState.groups.artists.items.slice(0, searchState.visible.artists).map((artist) => <SpotifyArtistRow key={artist.id} artist={artist} onOpen={() => open({ kind: 'artist', id: artist.id })} />)}
      </SpotifySearchSection>}
      {(tab === 'all' || tab === 'albums') && <SpotifySearchSection group="albums" state={searchState} onMore={() => requestGroup('albums')} onRetry={() => requestGroup('albums', true)} onDismiss={() => setSearchState((current) => dismissSpotifySearchGroup(current, 'albums'))}>
        {searchState.groups.albums.items.slice(0, searchState.visible.albums).map((album) => <SpotifyAlbumRow key={album.uri} album={album} adding={adding.has(album.uri)} added={spotifyMembership(album.inLibrary, album.uri, membership)} onAdd={() => { void add(album) }} onRemove={() => { void remove(album.uri) }} onOpen={() => pushAlbum(album.uri)} onPlaylist={onPlaylist} searchActions onPlay={() => { void playAlbum(album) }} playing={playingAlbum === album.uri || playingUri === album.uri} />)}
      </SpotifySearchSection>}
      {(tab === 'all' || tab === 'tracks') && <SpotifySearchSection group="tracks" state={searchState} onMore={() => requestGroup('tracks')} onRetry={() => requestGroup('tracks', true)} onDismiss={() => setSearchState((current) => dismissSpotifySearchGroup(current, 'tracks'))}>
        {searchState.groups.tracks.items.slice(0, searchState.visible.tracks).map((track, index) => {
          const open = () => { if (track.albumUri) pushAlbum(track.albumUri, track.uri) }
          const playback = searchTrackPlayback(track, index)
          const { name } = track
          return <div ref={track.uri === route.reveal ? restoredRow : undefined} className="spotify-row spotify-search-row playlist-draggable" key={track.uri} onDoubleClick={open} onPointerDown={(event) => beginPlaylistDrag(event, () => ({ kind: 'tracks', label: t`Track · ${name}`, uris: [track.uri] }))} onContextMenu={(event) => { event.preventDefault(); setMenu({ x: event.clientX, y: event.clientY, track }) }}>
            <SpotifyArtwork imageUrl={track.imageUrl} />
            <span className="spotify-copy"><strong>{name}</strong><small>{track.artist} · {track.album}</small></span>
            <SpotifyResultActions name={name} meta={formatTime(track.durationSecs)} onPlay={() => play(playback.id, [playback])} playing={playingUri === track.uri} adding={adding.has(track.uri)} added={spotifyMembership(track.inLibrary, track.uri, membership)} onAdd={() => { void addTrack(track.uri) }} onRemove={() => { void removeTrack(track.uri) }} onOpen={track.albumUri ? open : undefined} />
          </div>
        })}
      </SpotifySearchSection>}
    </div>
    {menu && <ContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}>
      <button disabled={adding.has(menu.track.uri) || spotifyMembership(menu.track.inLibrary, menu.track.uri, membership)} onClick={() => { const { uri } = menu.track; setMenu(undefined); void addTrack(uri) }}><Trans>Add to Library</Trans></button>
      <button onClick={() => {
        const { name, uri } = menu.track
        setMenu(undefined)
        onPlaylist({ kind: 'tracks', label: t`Track · ${name}`, uris: [uri] })
      }}><Trans>Add to Playlist…</Trans></button>
      <button disabled={!menu.track.albumUri} onClick={() => { const track = menu.track; setMenu(undefined); if (track.albumUri) pushAlbum(track.albumUri, track.uri) }}><Trans>Go to Album</Trans></button>
    </ContextMenu>}
  </div>
}
