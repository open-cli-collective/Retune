import { mergeConfig } from 'vitest/config'
import config from './vite.config.ts'

export default mergeConfig(config, { test: { setupFiles: ['test/english.ts'] } })
