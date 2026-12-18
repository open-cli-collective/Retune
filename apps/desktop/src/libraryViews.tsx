import type { TrackProjection } from './libraryData.ts'
import type { TrackSelection } from './trackSelection.ts'
import { memo, useCallback, useMemo, useSyncExternalStore, useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react'
import type { BrowseView, ColumnKey, Playing, PlaylistSubject, Selection, Settings, Source, Track } from './types.ts'
import { browseFacetValues, COLUMN_SPECS, DRAG_LOCAL_TYPE, DRAG_TYPE, facetLabel, formatTime, hasLocalTracks, isCurrentTrack, labels, moveBefore, resizedColumnWidth, resizedPaneHeight, trackColumnHeadings, trackGridColumns, visibleColumnOrder } from './ui.ts'
import { CheckboxMenu, ContextMenu, RatingStars } from './viewShared.tsx'
import { useTrackWindow } from './useTrackWindow.ts'

export function BrowserPane({ state, anchors, onActivate, onSelect, onPlay, onToggle, onPrefix, onNavigate }: {
  state: { source: Source; view: Pick<BrowseView, 'facets'> | null; viewKey?: string; browseKey: string; settings: Pick<Settings, 'browserPanes' | 'browserVisible' | 'ignoreLeadingThe'>; sel: Selection }
  anchors: { current: Partial<Record<keyof Selection, string>> }
  onActivate: (facet: keyof Selection) => void
  onSelect: (facet: keyof Selection, values: string[], anchor?: string) => void
  onPlay: (facet: keyof Selection, values: string[], anchor?: string) => void
  onToggle: (facet: keyof Selection) => void
  onNavigate: (facet: 'art' | 'alb', value: string) => void
  onPrefix: (event: React.KeyboardEvent, facet: keyof Selection) => boolean
}) {
  const [menu, setMenu] = useState<{ x: number; y: number; target?: { facet: 'art' | 'alb'; value: string } }>()
  const [height, setHeight] = useState(200)
  const pane = useRef<HTMLDivElement>(null)
  const resize = useRef<{ pointerId: number; startY: number; startHeight: number; maxHeight: number; zoom: number } | undefined>(undefined)
  const sourceLabels = labels[state.source].facets
  const values = (['cat', 'art', 'alb'] as const).map((facet) => browseFacetValues(state.view, state.viewKey, state.browseKey, facet, state.settings.ignoreLeadingThe))
  const facets: (keyof Selection)[] = ['cat', 'art', 'alb']
  const visible = facets.filter((facet) => state.settings.browserPanes[facet])
  if (!state.settings.browserVisible || !visible.length) return null
  const maxHeight = () => Math.max(90, (pane.current?.parentElement?.clientHeight ?? 340) - 140)
  const adjustHeight = (delta: number) => setHeight((current) => resizedPaneHeight(current, 0, delta, maxHeight(), 1))
  return <div ref={pane} className="browser-pane" style={{ height, flexBasis: height }}>
    <div className="browser-scroll"><div className="browser-columns" style={{ minWidth: `${visible.length * 200}px`, gridTemplateColumns: `repeat(${visible.length}, minmax(200px, 1fr))` }}>
      {facets.map((facet, index) => state.settings.browserPanes[facet] && <FacetColumn key={facet} facet={facet} title={sourceLabels[index]} values={values[index]} selected={state.sel[facet]} anchor={anchors.current[facet]} onActivate={() => onActivate(facet)} onSelect={(selected, anchor) => onSelect(facet, selected, anchor)} onPlay={(selected, anchor) => onPlay(facet, selected, anchor)} onPrefix={(event) => onPrefix(event, facet)} onContextMenu={(event, value) => {
        event.preventDefault()
        event.stopPropagation()
        setMenu({ x: event.clientX, y: event.clientY, target: state.source === 'music' && facet !== 'cat' && value !== undefined ? { facet, value } : undefined })
      }} />)}
    </div></div>
    {menu && <CheckboxMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)} items={facets.map((facet, index) => ({ key: facet, label: sourceLabels[index], checked: state.settings.browserPanes[facet], onChange: () => onToggle(facet) }))}>{menu.target && <button onClick={() => { setMenu(undefined); if (menu.target) onNavigate(menu.target.facet, menu.target.value) }}>{menu.target.facet === 'alb' ? 'View album in Spotify' : 'View artist albums in Spotify'}</button>}</CheckboxMenu>}
    <span className="browser-resize-handle" role="separator" aria-label="Resize column browser" aria-orientation="horizontal" tabIndex={0} onPointerDown={(event) => {
      if (event.button !== 0 || !pane.current) return
      event.preventDefault()
      event.currentTarget.setPointerCapture(event.pointerId)
      resize.current = {
        pointerId: event.pointerId,
        startY: event.clientY,
        startHeight: Number.parseFloat(getComputedStyle(pane.current).height),
        maxHeight: maxHeight(),
        zoom: Number(pane.current.closest<HTMLElement>('.app-shell')?.style.zoom) || 1,
      }
    }} onPointerMove={(event) => {
      const active = resize.current
      if (!active || active.pointerId !== event.pointerId) return
      setHeight(resizedPaneHeight(active.startHeight, active.startY, event.clientY, active.maxHeight, active.zoom))
    }} onPointerUp={(event) => {
      if (resize.current?.pointerId === event.pointerId) resize.current = undefined
    }} onPointerCancel={() => { resize.current = undefined }} onKeyDown={(event) => {
      if (event.key === 'ArrowUp') { event.preventDefault(); adjustHeight(-16) }
      if (event.key === 'ArrowDown') { event.preventDefault(); adjustHeight(16) }
    }} />
  </div>
}

const facetRowHeight = 17

function FacetColumn({ facet, title, values, selected, anchor, onActivate, onSelect, onPlay, onPrefix, onContextMenu }: {
  facet: keyof Selection
  title: string
  values: string[]
  selected?: string[]
  anchor?: string
  onActivate: () => void
  onSelect: (values: string[], anchor?: string) => void
  onPlay: (values: string[], anchor?: string) => void
  onPrefix: (event: React.KeyboardEvent) => boolean
  onContextMenu: (event: React.MouseEvent, value?: string) => void
}) {
  const [focused, setFocused] = useState<number | null>(null)
  // Prefix and arrow navigation scroll the anchor into view on the next frame.
  const anchorIndex = anchor === undefined ? 0 : values.indexOf(anchor) + 1
  const { scroll, readViewport, indices } = useTrackWindow(values.length + 1, facetRowHeight, anchorIndex)
  // Keep both Tab entry points and the focused button's neighbours in DOM order.
  const rows = new Set([0, values.length, ...indices])
  if (focused !== null && focused <= values.length) {
    rows.add(focused)
    if (focused > 0) rows.add(focused - 1)
    if (focused < values.length) rows.add(focused + 1)
  }
  const select = (value: string, event: React.MouseEvent) => {
    if (event.shiftKey) {
      const start = Math.max(0, values.indexOf(anchor ?? values[0]))
      const end = values.indexOf(value)
      onSelect(values.slice(Math.min(start, end), Math.max(start, end) + 1), anchor)
    } else if (event.metaKey || event.ctrlKey) {
      onSelect(selected?.includes(value) ? selected.filter((item) => item !== value) : [...(selected ?? []), value], value)
    } else {
      onSelect([value], value)
    }
  }
  return <div className="facet-column" data-facet={facet} onMouseDown={onActivate} onContextMenu={onContextMenu}>
    <div className="column-header">{title}</div>
    <div className="facet-list" ref={scroll} onScroll={readViewport}>
      <div style={{ position: 'relative', height: (values.length + 1) * facetRowHeight }}>
        {[...rows].sort((a, b) => a - b).map((index) => {
          const props = {
            'data-row-index': index,
            style: { top: index * facetRowHeight, height: facetRowHeight },
            onFocus: () => setFocused(index),
            onKeyDown: onPrefix,
          }
          if (index === 0) return <button key="all" {...props} className={!selected?.length ? 'active' : ''} onClick={() => onSelect([], undefined)} onDoubleClick={() => onPlay([], undefined)}>All ({values.length} {title}s)</button>
          const value = values[index - 1]
          const label = facetLabel(title, value)
          const meta = label !== value
          return <button key={`value:${value}`} {...props} className={`${selected?.includes(value) ? 'active' : ''} ${meta ? 'meta' : ''} ${index % 2 ? 'alternate' : ''}`} onClick={(event) => select(value, event)} onDoubleClick={() => onPlay([value], value)} onContextMenu={(event) => { event.currentTarget.focus(); onContextMenu(event, value) }} title={meta ? 'Tracks without genre metadata' : value}>{label}</button>
        })}
      </div>
    </div>
  </div>
}

export function AlbumRatingStrip({ album, rating, onRate }: { album: string; rating: number | null; onRate: (rating: number | null) => void }) {
  return <div className="album-rating-strip"><strong>{album}</strong><RatingStars rating={rating} explicit onRate={(stars) => onRate(stars === rating ? null : stars)} /></div>
}

type TrackCellData = Omit<Track, 'id'> & { id: number | null }

export function TrackCell({ track, column, facetTitle, playing, selected, onInfo, onRate }: {
  track: TrackCellData
  column: ColumnKey
  facetTitle: string
  playing: false | 'playing' | 'paused'
  selected: boolean
  onInfo?: () => void
  onRate?: (stars: number) => void
}) {
  if (column === 'disc') return <span className="track-number">{track.discNo ?? 1}</span>
  if (column === 'track') return <span className="track-number">{track.trackNo ?? ''}</span>
  if (column === 'name') return <span className="track-name" title={track.name}>{playing && <span className="playing-marker">{playing === 'playing' ? '▶' : '❚❚'}</span>}{track.isLocal && <span className="local-glyph" aria-label="Local file">⌂</span>}<span className="track-title">{track.name}</span>{selected && onInfo && <button className="info-button" aria-label={`Get info for ${track.name}`} onClick={(event) => { event.stopPropagation(); onInfo() }}>ⓘ</button>}</span>
  if (column === 'time') return <span className="track-number">{formatTime(track.durationSecs)}</span>
  if (column === 'artist') return <span title={track.art}>{track.art}</span>
  if (column === 'album') return <span title={track.alb}>{track.alb}</span>
  if (column === 'genre') {
    const label = facetLabel(facetTitle, track.cat)
    const meta = label !== track.cat
    return <span className={meta && !selected ? 'meta' : undefined} title={meta ? 'Tracks without genre metadata' : track.cat}>{label}</span>
  }
  if (column === 'plays') return <span className="track-number">{track.playCount || ''}</span>
  if (column === 'kind') return <span title={track.kind ?? undefined}>{track.kind ?? ''}</span>
  if (column === 'bitrate') return <span className="track-number">{track.bitrateKbps === null ? '' : `${track.bitrateKbps} kbps`}</span>
  if (column === 'lastPlayed') return <span className="track-number">{track.lastPlayedAt === null ? '' : new Date(track.lastPlayedAt * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' })}</span>
  if (column === 'added') return <span className="track-number">{track.addedAt === null ? '' : new Date(track.addedAt * 1000).toLocaleDateString()}</span>
  if (column === 'releaseDate') return <span className="track-number">{track.releaseDate ?? ''}</span>
  return <RatingStars rating={track.rating?.stars ?? null} explicit={track.rating?.explicit} onRate={onRate} />
}

export function TrackContextMenu({ x, y, onClose, onPlaylist, onGoToAlbum, onGoToArtist, onInfo, onMerge, onRemoveRetune, onRemoveSpotify }: {
  x: number; y: number; onClose: () => void; onPlaylist: () => void
  onGoToAlbum?: () => void; onGoToArtist?: () => void; onInfo?: () => void
  onMerge?: () => void; onRemoveRetune?: () => void; onRemoveSpotify?: () => void
}) {
  return <ContextMenu x={x} y={y} onClose={onClose}>
    <button onClick={() => { onClose(); onPlaylist() }}>Add to Playlist…</button>
    <button disabled={!onGoToAlbum} onClick={() => { onClose(); onGoToAlbum?.() }}>View album in Spotify</button>
    <button disabled={!onGoToArtist} onClick={() => { onClose(); onGoToArtist?.() }}>View artist albums in Spotify</button>
    <button disabled={!onInfo} onClick={() => { onClose(); onInfo?.() }}>Get Info</button>
    {onMerge && <button onClick={() => { onClose(); onMerge() }}>Merge tracks…</button>}
    {onRemoveRetune && <button onClick={() => { onClose(); onRemoveRetune() }}>Remove from Retune…</button>}
    {onRemoveSpotify && <button className="danger" onClick={() => { onClose(); onRemoveSpotify() }}>Remove from Spotify…</button>}
  </ContextMenu>
}

// Keep row geometry and input handlers on the live list. Cell content only
// depends on this track, its presentation and the commands available to it.
const LibraryCells = memo(function LibraryCells({ track: initial, projection, index, onEnabled, columns, facetTitle, playing, selected, onInfo, onRate }: {
  track: Track
  projection?: TrackProjection
  index: number
  onEnabled: (id: number, enabled: boolean) => void
  columns: ColumnKey[]
  facetTitle: string
  playing: false | 'playing' | 'paused'
  selected: boolean
  onInfo?: (id: number) => void
  onRate: (id: number, stars: number) => void
}) {
  const subscribe = useCallback((notify: () => void) =>
    projection?.subscribeRow(index, notify) ?? (() => {}), [projection, index])
  const track = useSyncExternalStore(subscribe,
    () => projection?.getSnapshot()[index] ?? initial)
  return <>
    <span className="track-enabled-cell"><input type="checkbox" checked={track.enabled} aria-label={`${track.enabled ? 'Exclude' : 'Include'} ${track.name} from sequential playback`} title={track.enabled ? 'Uncheck to skip during sequential playback' : 'Check to include in sequential playback'} onClick={(event) => event.stopPropagation()} onDoubleClick={(event) => event.stopPropagation()} onChange={(event) => onEnabled(track.id, event.target.checked)} /></span>
    {columns.map(column => <TrackCell key={column} track={track} column={column} facetTitle={facetTitle}
      playing={playing} selected={selected} onInfo={onInfo && (() => onInfo(track.id))}
      onRate={stars => onRate(track.id, stars)} />)}
  </>
})

type LibraryTrackListProps = Omit<React.ComponentProps<typeof TrackList>,
  'tracks' | 'selectedIds' | 'selectionAnchor' | 'onSelect' | 'onClearSelection'> & { selection: TrackSelection; projection: TrackProjection }

export function LibraryTrackList({ selection, projection, ...props }: LibraryTrackListProps) {
  const tracks = useSyncExternalStore(projection.subscribeLayout, projection.getLayout)
  const { ids, anchor } = useSyncExternalStore(selection.subscribe, selection.getSnapshot)
  return <TrackList {...props} projection={projection} tracks={tracks} selectedIds={ids} selectionAnchor={anchor}
    onClearSelection={() => selection.reset()}
    onSelect={(id, event) => selection.select(tracks, id, event.shiftKey, event.metaKey || event.ctrlKey)} />
}

export function TrackList({ tracks, projection, label, selectedIds, selectionAnchor, playing, columnOrder, columnWidths, hiddenColumns, sortColumn, sortDesc, empty, onActivate, onSetup, onSelect, onClearSelection, onPlay, onPreparePlay, onEnabled, onRate, onInfo, onPlaylist, onGoToAlbum, onGoToArtist, onReorder, onColumnWidths, onHiddenColumns, onSort, onPrefix, onMerge, onRemoveRetune, onRemoveSpotify }: {
  projection?: TrackProjection
  onPreparePlay?: (id: number) => void
  tracks: Track[]; label: (typeof labels)[Source]; selectedIds: ReadonlySet<number>; selectionAnchor?: number; playing: Playing | null
  columnOrder: ColumnKey[]; columnWidths: Partial<Record<ColumnKey, number>>; hiddenColumns: ColumnKey[]; sortColumn: ColumnKey | null; sortDesc: boolean; empty: boolean; onSelect: (id: number, event: Pick<React.MouseEvent | React.KeyboardEvent, 'shiftKey' | 'metaKey' | 'ctrlKey'>) => void; onPlay: (id: number) => void; onEnabled: (id: number, enabled: boolean) => void
  onRate: (id: number, stars: number) => void; onInfo: (id: number) => void; onReorder: (order: ColumnKey[]) => void
  onColumnWidths: (widths: Partial<Record<ColumnKey, number>>) => void
  onPlaylist: (subject: PlaylistSubject) => void
  onGoToAlbum: (track: Track) => void; onGoToArtist: (track: Track) => void
  onActivate: () => void; onSetup: () => void; onClearSelection: () => void; onHiddenColumns: (columns: ColumnKey[]) => void; onSort: (column: ColumnKey, desc: boolean) => void
  onPrefix?: (event: React.KeyboardEvent) => boolean
  onMerge?: (tracks: Track[]) => void; onRemoveRetune?: (tracks: Track[]) => void; onRemoveSpotify?: (track: Track) => void
}) {
  const [liveWidths, setLiveWidths] = useState(columnWidths)
  const [menu, setMenu] = useState<{ x: number; y: number; trackId?: number }>()
  const [focusedTrackId, setFocusedTrackId] = useState<number>()
  const rowHeight = 18
  let rovingIndex = focusedTrackId === undefined ? -1 : tracks.findIndex(track => track.id === focusedTrackId)
  if (rovingIndex < 0 && selectedIds.size) rovingIndex = tracks.findIndex(track => selectedIds.has(track.id))
  if (rovingIndex < 0 && tracks.length) rovingIndex = 0
  const rovingTrackId = tracks[rovingIndex]?.id
  const { scroll, readViewport, reveal, indices: rowIndices } = useTrackWindow(tracks.length, rowHeight, rovingIndex)
  const revealSelection = useEffectEvent((id: number) => {
    const index = tracks.findIndex((track) => track.id === id)
    if (index >= 0) { reveal(index); setFocusedTrackId(id) }
  })
  useLayoutEffect(() => {
    if (selectionAnchor !== undefined) revealSelection(selectionAnchor)
  }, [selectionAnchor])
  const headerDragged = useRef(false)
  const columnDrag = useRef<{ column: ColumnKey; pointerId: number; startX: number; element: HTMLSpanElement } | undefined>(undefined)
  const resize = useRef<{ column: ColumnKey; pointerId: number; startX: number; startWidth: number; scale: number } | undefined>(undefined)
  useEffect(() => setLiveWidths(columnWidths), [columnWidths])
  const headings = trackColumnHeadings(label)
  const visibleColumns = useMemo(() => visibleColumnOrder(columnOrder, hiddenColumns), [columnOrder, hiddenColumns])
  const columns = trackGridColumns(visibleColumns, liveWidths)
  const moveColumn = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = columnDrag.current
    if (!active || active.pointerId !== event.pointerId) return
    if (Math.abs(event.clientX - active.startX) > 4) {
      headerDragged.current = true
      active.element.classList.add('dragging')
    }
  }
  const endColumn = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = columnDrag.current
    if (!active || active.pointerId !== event.pointerId) return
    active.element.classList.remove('dragging')
    columnDrag.current = undefined
    if (!headerDragged.current) return
    const target = visibleColumns.find((column) => {
      const element = event.currentTarget.parentElement?.querySelector<HTMLElement>(`[data-column="${column}"]`)
      return element != null && event.clientX < element.getBoundingClientRect().left + element.getBoundingClientRect().width / 2
    })
    onReorder(moveBefore(columnOrder, active.column, target))
  }
  const beginResize = (event: React.PointerEvent<HTMLSpanElement>, column: ColumnKey) => {
    event.preventDefault()
    event.stopPropagation()
    headerDragged.current = true
    event.currentTarget.setPointerCapture(event.pointerId)
    const element = event.currentTarget.parentElement
    const startWidth = element?.getBoundingClientRect().width ?? 60
    resize.current = { column, pointerId: event.pointerId, startX: event.clientX, startWidth, scale: element?.offsetWidth ? startWidth / element.offsetWidth : 1 }
  }
  const moveResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = resize.current
    if (!active || active.pointerId !== event.pointerId) return
    setLiveWidths((widths) => ({ ...widths, [active.column]: resizedColumnWidth(active.startWidth, active.startX, event.clientX, active.scale) }))
  }
  const endResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    const active = resize.current
    if (!active || active.pointerId !== event.pointerId) return
    const width = resizedColumnWidth(active.startWidth, active.startX, event.clientX, active.scale)
    resize.current = undefined
    onColumnWidths({ ...columnWidths, [active.column]: width })
  }
  const cancelResize = (event: React.PointerEvent<HTMLSpanElement>) => {
    if (resize.current?.pointerId !== event.pointerId) return
    resize.current = undefined
    setLiveWidths(columnWidths)
  }
  const currentTracks = () => projection?.getSnapshot() ?? tracks
  const menuIndex = menu?.trackId === undefined ? -1 : tracks.findIndex(track => track.id === menu.trackId)
  const menuTrack = tracks[menuIndex]
  return <div className="track-list" style={{ '--track-row-height': `${rowHeight}px` } as React.CSSProperties} onMouseDown={onActivate}>
    <div ref={scroll} onScroll={readViewport} className={`track-scroll ${empty ? 'empty-library' : ''}`} aria-label="Library tracks" onClick={(event) => { if (event.target === event.currentTarget || (event.target as HTMLElement).classList.contains('track-window')) onClearSelection() }}><div className="track-table"><div className="track-row track-header" style={{ gridTemplateColumns: columns }} onContextMenu={(event) => {
      event.preventDefault()
      setMenu({ x: event.clientX, y: event.clientY })
    }}><span className="track-enabled-cell" />{visibleColumns.map((column) => <span key={column} data-column={column} className={COLUMN_SPECS[column].numeric ? 'track-number' : ''} onPointerDown={(event) => {
      if (event.button !== 0) return
      headerDragged.current = false
      columnDrag.current = { column, pointerId: event.pointerId, startX: event.clientX, element: event.currentTarget }
      event.currentTarget.setPointerCapture(event.pointerId)
    }} onPointerMove={moveColumn} onPointerUp={endColumn} onPointerCancel={() => {
      columnDrag.current?.element.classList.remove('dragging')
      columnDrag.current = undefined
    }} onClick={() => {
      if (headerDragged.current) return
      onSort(column, sortColumn === column ? !sortDesc : false)
    }}><span className="track-header-label">{headings[column]}{sortColumn === column ? sortDesc ? ' ▼' : ' ▲' : ''}</span><span className="column-resize-handle" draggable={false} onPointerDown={(event) => beginResize(event, column)} onPointerMove={moveResize} onPointerUp={endResize} onPointerCancel={cancelResize} onClick={(event) => {
      event.preventDefault()
      event.stopPropagation()
    }} onDragStart={(event) => {
      event.preventDefault()
      event.stopPropagation()
    }} /></span>)}</div>
      {empty ? <div className="empty-prompt"><span className="empty-glyph" aria-hidden="true">♪</span><strong>Your library is empty</strong><span>Connect Spotify and sync to pull your saved music into a local overlay.</span><button onClick={onSetup}>Set Up Library…</button></div> : <div className="track-window" role="list" aria-label="Tracks" style={{ height: tracks.length * rowHeight }}>{rowIndices.map((index) => {
        const track = tracks[index]
        const isPlaying = isCurrentTrack(playing, track)
        return <div key={track.id} data-track-id={track.id} role="listitem" aria-posinset={index + 1} aria-setsize={tracks.length} aria-label={`${track.name} by ${track.art}`} data-keyboard-row tabIndex={rovingTrackId === track.id ? 0 : -1} draggable className={`track-row ${index % 2 ? 'alternate' : ''} ${selectedIds.has(track.id) ? 'selected' : ''} ${isPlaying ? 'playing' : ''}`} style={{ gridTemplateColumns: columns, top: index * rowHeight }} onFocus={() => setFocusedTrackId(track.id)} onMouseDown={(event) => {
          // A double-click commits on release. Use only its second press so
          // browsing, hovering and single selection never fetch audio.
          if (event.detail === 2 && event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey
            && track.enabled && track.uri.startsWith('spotify:track:') && !(event.target as Element).closest('input,button,[role="button"]')) {
            onPreparePlay?.(track.id)
          }
        }} onClick={(event) => { setFocusedTrackId(track.id); onSelect(track.id, event) }} onDoubleClick={() => onPlay(track.id)} onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return
          if (event.key === 'Enter') {
            event.preventDefault()
            onPlay(track.id)
            return
          }
          if (onPrefix?.(event)) return
          if (event.key === ' ') {
            event.preventDefault()
            onSelect(track.id, event)
            return
          }
          if (!['ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return
          event.preventDefault()
          const index = tracks.findIndex((candidate) => candidate.id === track.id)
          const nextIndex = event.key === 'Home' ? 0 : event.key === 'End' ? tracks.length - 1 : Math.max(0, Math.min(tracks.length - 1, index + (event.key === 'ArrowUp' ? -1 : 1)))
          const next = tracks[nextIndex]
          if (!next) return
          reveal(nextIndex)
          setFocusedTrackId(next.id)
          onSelect(next.id, event)
          window.requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-track-id="${next.id}"]`)?.focus())
        }} onDragStart={(event) => {
          const dragged = selectedIds.has(track.id) ? tracks.filter((candidate) => selectedIds.has(candidate.id)) : [track]
          event.dataTransfer.effectAllowed = 'copy'
          const subject = { kind: 'tracks', label: dragged.length === 1 ? `Track · ${dragged[0].name}` : `${dragged.length} tracks`, uris: dragged.map((candidate) => candidate.uri) } satisfies PlaylistSubject
          event.dataTransfer.setData(DRAG_TYPE, JSON.stringify(subject))
          if (hasLocalTracks(subject)) event.dataTransfer.setData(DRAG_LOCAL_TYPE, '')
        }} onContextMenu={(event) => {
          event.preventDefault()
          event.currentTarget.focus()
          if (!selectedIds.has(track.id)) onSelect(track.id, event)
          setMenu({ x: event.clientX, y: event.clientY, trackId: track.id })
        }}>
          <LibraryCells track={track} projection={projection} index={index} onEnabled={onEnabled} columns={visibleColumns} facetTitle={headings.genre} selected={selectedIds.has(track.id)}
            playing={isPlaying ? playing?.isPlaying ? 'playing' : 'paused' : false}
            onInfo={selectedIds.has(track.id) ? onInfo : undefined} onRate={onRate} />
        </div>
      })}</div>}
    </div></div>
    {menu && (menu.trackId === undefined
      ? <CheckboxMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)} items={columnOrder.map((column) => ({
        key: column,
        label: headings[column],
        checked: !hiddenColumns.includes(column),
        disabled: column === 'name',
        onChange: (checked) => onHiddenColumns(checked ? hiddenColumns.filter((hidden) => hidden !== column) : [...hiddenColumns, column]),
      }))} />
      : <TrackContextMenu x={menu.x} y={menu.y} onClose={() => setMenu(undefined)}
        onPlaylist={() => {
          const target = tracks.find((track) => track.id === menu.trackId)
          if (!target) return
          const selected = selectedIds.has(target.id) ? tracks.filter((track) => selectedIds.has(track.id)) : [target]
          onPlaylist({ kind: 'tracks', label: selected.length === 1 ? `Track · ${selected[0].name}` : `${selected.length} tracks`, uris: selected.map((track) => track.uri) })
        }}
        onGoToAlbum={menuTrack && !menuTrack.isLocal ? () => onGoToAlbum(currentTracks()[menuIndex]) : undefined}
        onGoToArtist={menuTrack && !menuTrack.isLocal ? () => onGoToArtist(currentTracks()[menuIndex]) : undefined}
        onInfo={menuTrack ? () => onInfo(menuTrack.id) : undefined}
        onMerge={onMerge && selectedIds.size > 1 ? () => onMerge(currentTracks().filter((track) => selectedIds.has(track.id))) : undefined}
        onRemoveRetune={onRemoveRetune && menuTrack ? () => onRemoveRetune(selectedIds.has(menuTrack.id) ? currentTracks().filter((track) => selectedIds.has(track.id)) : [currentTracks()[menuIndex]]) : undefined}
        onRemoveSpotify={onRemoveSpotify && menuTrack?.uri.startsWith('spotify:track:') && selectedIds.size <= 1 ? () => onRemoveSpotify(currentTracks()[menuIndex]) : undefined}
      />)}
  </div>
}
