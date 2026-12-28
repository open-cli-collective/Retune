import { plural, t } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import { useEffect, useRef, useState } from 'react'
import { appGateway } from './appGateway.ts'
import { initialState } from './appState.ts'
import { formatMoment, formatNumber } from './formats.ts'
import { lastfmGateway } from './lastfmGateway.ts'
import { messageText } from './messages.ts'
import type { LastFmImportState } from './types.ts'
import { useTauriInvalidationSnapshot } from './useTauriInvalidationSnapshot.ts'

function message(reason: unknown): string {
  return typeof reason === 'string' ? reason : reason instanceof Error ? reason.message : t`Couldn’t complete Last.fm sync. Retry or check the Bug tab in Preferences.`
}

function syncingText(pages: LastFmImportState['syncProgress']) {
  if (pages?.totalPages == null) return t`Preparing Last.fm sync…`
  if (pages.downloadedPages >= pages.totalPages) return t`Reconciling downloaded plays…`
  const downloaded = formatNumber(pages.downloadedPages)
  return t`Downloaded ${downloaded} of ${plural(pages.totalPages, { one: '# page', other: '# pages' })}`
}

function syncedText({ lastSyncedAt, pendingReview }: Pick<LastFmImportState, 'lastSyncedAt' | 'pendingReview'>) {
  if (!lastSyncedAt) return t`Sync new Last.fm plays into your library.`
  const time = formatMoment(lastSyncedAt)
  const synced = t`Last synced ${time}`
  return pendingReview ? `${synced} · ${plural(pendingReview, { one: '# play needs review', other: '# plays need review' })}` : synced
}

export function LastFmSync({ state }: { state: LastFmImportState }) {
  const { t } = useLingui()
  const [account, setAccount] = useState(initialState.lastfm)
  const [progress, setProgress] = useState<Awaited<ReturnType<typeof lastfmGateway.syncStatus>> | null>(null)
  const [pending, setPending] = useState<'sync' | 'connect' | 'finish' | 'preferences' | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [pollError, setPollError] = useState<string | null>(null)
  const [accountError, setAccountError] = useState<string | null>(null)
  const generation = useRef(0)
  const running = useRef(false)
  useTauriInvalidationSnapshot('lastfm-changed', lastfmGateway.accountState, (next) => { if (next) { setAccount(next); setAccountError(null) } }, (reason) => setAccountError(message(reason)))
  const syncing = pending === 'sync' || state.syncing
  const view = syncing ? progress ?? state : state
  useEffect(() => {
    if (!state.syncing && pending !== 'sync') return
    let active = true
    const operation = generation.current
    const current = () => active && operation === generation.current
    let timer: ReturnType<typeof setTimeout>
    const poll = async () => {
      try {
        const next = await lastfmGateway.syncStatus()
        if (current()) { setProgress(next); setPollError(null) }
      } catch (reason) {
        if (current()) setPollError(message(reason))
      } finally {
        if (current()) timer = setTimeout(() => void poll(), 750)
      }
    }
    void poll()
    return () => { active = false; clearTimeout(timer) }
  }, [state.syncing, pending])
  // Invalidation snapshots remain authoritative once the operation finishes.
  const displayed = syncing ? view : state
  const action = async (kind: 'sync' | 'connect' | 'finish' | 'preferences') => {
    if (running.current) return
    running.current = true
    generation.current += 1
    setPending(kind)
    setProgress(null)
    setError(null)
    setPollError(null)
    try {
      if (kind === 'sync') setProgress(await lastfmGateway.syncPlays())
      else if (kind === 'connect') setAccount(await lastfmGateway.connectAccount())
      else if (kind === 'finish') setAccount(await lastfmGateway.finishAccount())
      else await appGateway.openPreferences()
    } catch (reason) {
      setError(message(reason))
    } finally {
      running.current = false
      setPending(null)
    }
  }
  const needsConnection = !account.connected || account.reconnectRequired
  const stateProblem = account.problem ?? displayed.syncProblem
  const problem = error ?? accountError ?? (syncing ? pollError : null) ?? (stateProblem && messageText(stateProblem))
  const pages = view.syncProgress
  const status = problem ?? (!account.available ? t`Last.fm is unavailable in this build.` : syncing ? syncingText(pages) : syncedText(displayed))
  return <section className="import-sync" aria-label={t`Last.fm sync`}>
    <div className="import-sync-copy"><strong>Last.fm{account.username ? ` · ${account.username}` : ''}</strong>
      <span role={problem ? 'alert' : 'status'}>{status}</span>
      {syncing && <progress aria-label={t`Last.fm sync progress`} max={pages?.totalPages || 1} value={pages?.totalPages ? pages.downloadedPages : undefined} />}
    </div>
    <div className="import-sync-actions">
      {account.available && (account.pending
        ? <button type="button" disabled={!!pending} onClick={() => void action('finish')}><Trans>Finish connecting</Trans></button>
        : needsConnection ? <button type="button" disabled={!!pending} onClick={() => void action('connect')}>{account.reconnectRequired ? t`Reconnect Last.fm` : t`Connect Last.fm`}</button>
          : <button type="button" className="primary" disabled={syncing} onClick={() => void action('sync')}>{syncing ? t`Syncing…` : problem ? t`Retry sync` : t`Sync now`}</button>)}
      {problem && <button type="button" disabled={!!pending} onClick={() => void action('preferences')}><Trans>Connection settings / logs</Trans></button>}
    </div>
  </section>
}
