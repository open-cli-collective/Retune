import { useEffect, useEffectEvent, useSyncExternalStore, type PointerEvent as ReactPointerEvent } from 'react'
import type { PlaylistSubject } from './types.ts'

// Tauri's native file-drop handler consumes every drop in the window, so HTML
// drag-and-drop never reaches the page. In-app drags use pointer events instead.
export type PlaylistDrag = { subject: PlaylistSubject; x: number; y: number; playlistId?: string; labelled: boolean }

const THRESHOLD = 4
const SCROLL_EDGE = 24
const SCROLL_STEP = 8
const CONTROLS = 'button:not(.spotify-copy-button), input, select, textarea, a'

let current: PlaylistDrag | undefined
const subscribers = new Set<() => void>()
let dropHandler: ((playlistId: string, subject: PlaylistSubject) => void) | undefined

const publish = (next: PlaylistDrag | undefined) => {
  current = next
  subscribers.forEach((notify) => notify())
}
const subscribe = (notify: () => void) => {
  subscribers.add(notify)
  return () => { subscribers.delete(notify) }
}

export const usePlaylistDrag = <T>(select: (drag: PlaylistDrag | undefined) => T) => useSyncExternalStore(subscribe, () => select(current))

export function usePlaylistDrop(onDrop: (playlistId: string, subject: PlaylistSubject) => void) {
  const drop = useEffectEvent(onDrop)
  useEffect(() => {
    const handler = (playlistId: string, subject: PlaylistSubject) => drop(playlistId, subject)
    dropHandler = handler
    return () => { if (dropHandler === handler) dropHandler = undefined }
  }, [])
}

/** Starts a drag once the pointer moves. `reorders` rows only show the label over the sidebar. */
export const beginPlaylistDrag = (event: ReactPointerEvent, subjectOf: () => PlaylistSubject, reorders = false) => {
  if (event.button !== 0 || (event.target as Element).closest(CONTROLS)) return
  const { pointerId, clientX: startX, clientY: startY } = event
  let subject: PlaylistSubject | undefined
  let cancelled = false
  let point = { x: startX, y: startY }
  let scroller: number | undefined

  const track = () => {
    if (!subject || cancelled) return
    const under = document.elementFromPoint(point.x, point.y)
    const playlistId = under?.closest<HTMLElement>('[data-playlist-id]')?.dataset.playlistId
    publish({ subject, ...point, playlistId, labelled: !reorders || Boolean(under?.closest('.sidebar')) })
  }
  const autoScroll = () => {
    const list = document.querySelector('.playlist-list')
    if (!list) return
    const bounds = list.getBoundingClientRect()
    if (point.x < bounds.left || point.x > bounds.right) return
    const step = point.y < bounds.top + SCROLL_EDGE ? -SCROLL_STEP : point.y > bounds.bottom - SCROLL_EDGE ? SCROLL_STEP : 0
    if (!step) return
    const before = list.scrollTop
    list.scrollTop += step
    if (list.scrollTop !== before) track()
  }
  const cancel = () => {
    cancelled = true
    window.clearInterval(scroller)
    publish(undefined)
  }
  const stop = () => {
    window.clearInterval(scroller)
    window.removeEventListener('pointermove', move)
    window.removeEventListener('pointerup', up)
    window.removeEventListener('pointercancel', abort)
    window.removeEventListener('blur', abort)
    window.removeEventListener('keydown', key, true)
    window.removeEventListener('selectstart', prevent, true)
    window.removeEventListener('dragstart', prevent, true)
    publish(undefined)
  }
  const abort = () => stop()
  const prevent = (nativeEvent: Event) => nativeEvent.preventDefault()
  const move = (nativeEvent: PointerEvent) => {
    if (nativeEvent.pointerId !== pointerId) return
    if (!(nativeEvent.buttons & 1)) { stop(); return }
    point = { x: nativeEvent.clientX, y: nativeEvent.clientY }
    if (!subject) {
      if (Math.hypot(point.x - startX, point.y - startY) < THRESHOLD) return
      subject = subjectOf()
      scroller = window.setInterval(autoScroll, 16)
    }
    track()
  }
  const up = (nativeEvent: PointerEvent) => {
    if (nativeEvent.pointerId !== pointerId) return
    point = { x: nativeEvent.clientX, y: nativeEvent.clientY }
    track()
    const target = cancelled ? undefined : current?.playlistId
    const dragged = subject
    stop()
    if (!dragged) return
    // The release can still click whatever is under the pointer, or double-click
    // (and so play) a row when the drag began right after a click.
    const clicks = ['click', 'dblclick']
    clicks.forEach((type) => window.addEventListener(type, swallow, true))
    window.setTimeout(() => clicks.forEach((type) => window.removeEventListener(type, swallow, true)), 0)
    if (target) dropHandler?.(target, dragged)
  }
  const swallow = (nativeEvent: Event) => {
    nativeEvent.preventDefault()
    nativeEvent.stopPropagation()
  }
  const key = (nativeEvent: KeyboardEvent) => {
    if (nativeEvent.key !== 'Escape' || !subject || cancelled) return
    nativeEvent.preventDefault()
    nativeEvent.stopPropagation()
    cancel()
  }
  window.addEventListener('pointermove', move)
  window.addEventListener('pointerup', up)
  window.addEventListener('pointercancel', abort)
  window.addEventListener('blur', abort)
  window.addEventListener('keydown', key, true)
  window.addEventListener('selectstart', prevent, true)
  window.addEventListener('dragstart', prevent, true)
}
