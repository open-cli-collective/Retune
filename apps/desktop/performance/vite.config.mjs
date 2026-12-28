import { defineConfig } from 'vite'
import { lingui } from '@lingui/vite-plugin'
import react from '@vitejs/plugin-react'
import { fileURLToPath } from 'node:url'
const native = fileURLToPath(new URL('./native.ts', import.meta.url))
export default defineConfig({
  plugins: [lingui({ macroTransform: true }), react()],
  resolve: { alias: Object.fromEntries(['core', 'event', 'window'].map(name => [`@tauri-apps/api/${name}`, native])) },
  server: { host: '127.0.0.1', port: 5185, strictPort: true },
})
