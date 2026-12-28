import { plural } from '@lingui/core/macro'
import { Trans, useLingui } from '@lingui/react/macro'
import { formatNumber } from './formats.ts'
import type { ShadowProgress as Progress } from './spotifyGateway'

export function ShadowProgress({ progress }: { progress?: Progress }) {
  const { t } = useLingui()
  const saving = progress && progress.completed === progress.total
  const completed = formatNumber(progress?.completed ?? 0)
  const label = !progress ? t`Connecting to Spotify and reading playlist…`
    : saving ? t`Saving shadow…`
    : t`Loaded details for ${completed} of ${plural(progress.total, { one: '# song', other: '# songs' })}`
  return <div className="shadow-progress" role="status">
    <span>{label}</span>
    <progress aria-label={label} max={progress?.total || 1} value={progress && !saving ? progress.completed : undefined} />
    <small><Trans>Large playlists may take a little longer.</Trans></small>
  </div>
}
