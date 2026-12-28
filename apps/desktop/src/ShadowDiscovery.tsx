import { Trans, useLingui } from '@lingui/react/macro'
import { ShadowProgress } from './ShadowProgress'
import type { ShadowProgress as ShadowProgressValue } from './spotifyGateway'
import { useEffect, useRef, useState } from 'react'
import { spotifyGateway } from './spotifyGateway'
import type { PlaylistListView, ShadowCandidate } from './types'
import { roomFor } from './ui.ts'
import { ModalDialog } from './viewShared'

export function ShadowDiscovery({ playlists, onClose }: { playlists: PlaylistListView[]; onClose: () => void }) {
  const { t } = useLingui()
  const [candidates, setCandidates] = useState<ShadowCandidate[]>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState<string>()
  const [progress, setProgress] = useState<ShadowProgressValue>()
  const pending = useRef(false)
  const [retry, setRetry] = useState(0)
  useEffect(() => {
    let active = true
    setError('')
    setCandidates(undefined)
    spotifyGateway.discoverShadows().then(rows => { if (active) setCandidates(rows) })
      .catch(error => { if (active) setError(String(error)) })
    return () => { active = false }
  }, [retry])
  const shadow = async (candidate: ShadowCandidate) => {
    if (pending.current) return
    pending.current = true
    setBusy(candidate.id)
    setProgress(undefined)
    setError('')
    try { await spotifyGateway.shadowPlaylist(candidate.id, candidate.account, setProgress) }
    catch (error) { setError(String(error)) }
    finally { pending.current = false; setBusy(undefined) }
  }
  return <ModalDialog className="get-info shadow-discovery" labelledBy="shadow-discovery-title" onCancel={busy ? undefined : onClose} closeOnBackdrop>
    <h2 id="shadow-discovery-title"><Trans>Shadow playlists</Trans></h2>
    <p><Trans>Keep a read-only copy of a saved Spotify playlist in Retune. Shadows refresh automatically and keep their last successful tracks if refresh fails.</Trans></p>
    <p><Trans>Discover Weekly and Release Radar appear here when saved in your Spotify library.</Trans></p>
    {busy && <ShadowProgress progress={progress} />}
    {error && <p role="alert">{error}</p>}
    {!candidates && !error && <p role="status"><Trans>Discovering your saved playlists…</Trans></p>}
    <div className="shadow-candidates">{candidates?.map(candidate => {
      const { id, name, owner } = candidate
      const shadowed = playlists.some(p => p.id === id && p.shadow)
      return <div className="shadow-candidate" key={id}>
        <div><strong>{name}</strong><small><Trans>by {owner}</Trans></small></div>
        <button type="button" {...roomFor(t`Shadow`, t`Shadowing…`, t`Shadowed`)} disabled={!!busy || shadowed} aria-label={t`Shadow ${name}`} onClick={() => void shadow(candidate)}>{busy === id ? t`Shadowing…` : shadowed ? t`Shadowed` : t`Shadow`}</button>
      </div>
    })}</div>
    {candidates?.length === 0 && <p><Trans>No saved playlists from other creators were found.</Trans></p>}
    <div className="modal-actions"><button type="button" disabled={!!busy} onClick={() => setRetry(r => r + 1)}><Trans>Discover again</Trans></button><button type="button" disabled={!!busy} onClick={onClose}><Trans>Done</Trans></button></div>
  </ModalDialog>
}
