// The webview may be suspended on a locked desktop. Once the library
// appears, hand the rest of the offline scenario to the native host.
import {invoke} from '@tauri-apps/api/core'

const librarySize = 4000
const observer = new MutationObserver(ready)
function ready() {
  if (!document.querySelector(`[data-track-id][aria-setsize="${librarySize}"]`)) return
  observer.disconnect()
  invoke('study_record', {value: document.visibilityState})
}
observer.observe(document, {childList:true, subtree:true, attributes:true, attributeFilter:['aria-setsize']})
ready()
