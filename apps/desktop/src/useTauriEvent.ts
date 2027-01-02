import { useEffect, useEffectEvent } from 'react'
import { listen } from '@tauri-apps/api/event'

export function useTauriEvent<T = unknown>(event: string, handler: (payload: T) => void, onError: (error: unknown) => void = () => {}) {
  const handle = useEffectEvent(handler)
  const reportError = useEffectEvent(onError)
  useEffect(() => {
    let active = true
    const sub = listen<T>(event, ({ payload }) => { if (active) handle(payload) })
    void sub.catch((error) => { if (active) reportError(error) })
    return () => {
      active = false
      void sub.then((stop) => stop()).catch(() => {})
    }
  }, [event])
}
