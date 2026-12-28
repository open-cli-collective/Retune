import { readdirSync } from 'node:fs'
import { defineConfig } from '@lingui/conf'
import { formatter } from '@lingui/format-po'
import { createSwcExtractor } from '@lingui/native-tools'

export default defineConfig({
  sourceLocale: 'en',
  // Every language that has a catalog.
  locales: readdirSync(new URL('src/locales', import.meta.url)).flatMap((file) => file.match(/^(.+)\.po$/)?.[1] ?? []),
  // What is not translated yet appears in English.
  fallbackLocales: { default: 'en' },
  catalogs: [{ path: 'src/locales/{locale}', include: ['src'] }],
  extractors: [createSwcExtractor()],
  // Line numbers would change with every edit of the code.
  format: formatter({ lineNumbers: false }),
})
