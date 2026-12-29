import {invoke} from '@tauri-apps/api/core'
import {getCurrentWindow} from '@tauri-apps/api/window'

const report = value => invoke('study_record', {value})
const $ = selector => document.querySelector(selector)
const frame = () => new Promise(resolve => requestAnimationFrame(resolve))
const settle = () => new Promise(resolve => setTimeout(resolve, 300))
const librarySize = 4000
const library = () => $(`[data-track-id][aria-posinset="1"][aria-setsize="${librarySize}"]`)
const queue = () => $('[data-import-nav="queue"]')?.ariaLabel?.replaceAll(',', '') || ''
const edit = (field, value) => {
  field.focus()
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, value)
  field.dispatchEvent(new Event('input', { bubbles: true }))
}
async function presented(key, ready) {
  const deadline = performance.now() + 15000
  do {
    await frame()
    if (performance.now() > deadline) throw Error(key + ' timed out')
  } while (!ready())
  await frame()
  if (!ready() || document.hidden) throw Error(key + ' unstable or hidden')
}
let timed = false
const durations = {}
async function measure(key, action, ready) {
  await settle()
  await frame()
  if (ready()) throw Error(key + ' already satisfied')
  const start = timed ? performance.now() : 0
  action()
  await presented(key, ready)
  if (timed) durations[key] = performance.now() - start
}

async function main() {
  await presented('startup', library)
  timed = await report({event:'ready', viewport:[innerWidth, innerHeight]})
  const search = value => edit($('input.search'), value)
  await measure('search', () => search('Track 03123'),
    () => $('[data-track-id="3124"][aria-setsize="1"]'))
  await measure('clear', () => search(''), library)
  const sort = () => $('.track-header [data-column="plays"]').click()
  await measure('sort', sort, () => library()?.dataset.trackId === String(librarySize))
  await measure('reverse', sort, () => library()?.dataset.trackId === '1')
  await measure('playlist', () => $('.playlist-row').click(),
    () => $('.playlist-track-row[aria-setsize="4100"][aria-posinset="1"]')?.ariaLabel.includes('Track 00000'))
  await measure('library', () => $('.source-row').click(), library)
  await measure('play', () => library().dispatchEvent(new MouseEvent('dblclick', {bubbles:true})),
    () => $('[aria-label="Pause"]'))
  await settle()
  $('[aria-label="Pause"]').click()
  await presented('pause', () => !$('[aria-label="Pause"]'))
  await settle()
  await report({event:'opening', durations})
  await invoke('open_lastfm_importer')
}

async function review() {
  await presented('review', () => queue().includes('of 8000'))
  timed = await report({event:'review', viewport:[innerWidth, innerHeight]})
  const filter = value => edit($('input[aria-label="Filter import queue"]'), value)
  await measure('importFilter', () => filter('Batch 8000'), () => queue().includes('of 1: Batch 8000'))
  await measure('importClear', () => filter(''), () => queue().includes('of 8000'))
  await report({event:'done', durations})
}

const run = getCurrentWindow().label === 'main' ? main : review
run().catch(error => report({event:'error', message:String(error), queue:queue(),
  first:library()?.dataset.trackId, text:document.body.innerText.slice(0,420)}))
