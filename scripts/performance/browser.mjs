// Serve only the two production fixture bundles, with no external requests.
import { createRequire } from 'node:module'
import path from 'node:path'

const require = createRequire(import.meta.url)
const driver = process.env.PLAYWRIGHT_CORE || 'playwright-core'
const { webkit } = require(driver)
const playwright = require(driver + '/package.json').version
const [dir, arm, mode] = process.argv.slice(2)
const timed = mode === '--guarded-trial'
const root = path.resolve(dir, arm)
const browser = await webkit.launch({ headless: true })
const durations = {}
const errors = []
try {
  for (const view of ['index', 'importer']) {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 }, locale: 'en-US' })
    page.setDefaultTimeout(8000)
    page.on('pageerror', e => errors.push(e.message))
    await page.route('**/*', async route => {
      const url = new URL(route.request().url())
      const file = path.resolve(root, '.' + url.pathname)
      if (url.origin !== 'http://localhost' || !file.startsWith(root + path.sep)) return route.abort()
      await route.fulfill({ path: file }).catch(() => route.abort())
    })
    await page.goto('http://localhost/performance/' + view + '.html?queueFixture&language=en')
    const importer = view === 'importer'
    await page.waitForSelector(importer
      ? '[data-import-nav="queue"][aria-label*="8,000"], [data-import-nav="queue"][aria-label*="8000"]'
      : '[data-track-id="1"][aria-setsize="4000"]')
    await page.waitForTimeout(300)
    Object.assign(durations, await page.evaluate(async ({importer, timed}) => {
      const results = {}
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve))
      const input = document.querySelector(importer ? 'input[aria-label="Filter import queue"]' : 'input.search')
      input.focus()
      const edit = value => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, value)
        input.dispatchEvent(new Event('input', { bubbles: true }))
      }
      const measure = async (key, action, ready) => {
        await frame()
        if (ready()) throw Error(key + ' already satisfied')
        const start = timed ? performance.now() : 0
        let remaining = 300
        action()
        do {
          if (--remaining === 0) throw Error(key + ' never produced expected rows: ' + document.querySelector('[data-import-nav=queue]')?.ariaLabel)
          await frame()
        } while (!ready())
        await frame()
        if (!ready()) throw Error(key + ' changed before presentation')
        if (timed) results[key] = performance.now() - start
      }
      if (importer) {
        const first = () => document.querySelector('[data-import-nav="queue"]')?.ariaLabel || ''
        await measure('importFilter', () => edit('Batch 8000'), () => first().includes('of 1: Batch 8000'))
        await measure('importClear', () => edit(''), () => first().replaceAll(",", "").includes("of 8000"))
      } else {
        await measure('search', () => edit('Track 3123'), () =>
          !!document.querySelector('[data-track-id="3124"][aria-setsize="1"]'))
        await measure('clear', () => edit(''), () =>
          !!document.querySelector('[data-track-id="1"][aria-setsize="4000"]'))
      }
      return results
    }, {importer, timed}))
    await page.close()
    if (errors.length) throw Error(errors.join(', '))
  }
  console.log(JSON.stringify({ playwright, webkit: browser.version(), durations }))
} finally {
  await browser.close()
}
