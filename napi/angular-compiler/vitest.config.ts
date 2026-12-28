import { defineConfig } from 'vitest/config'

export default defineConfig({ test: { globalSetup: './test/watchdog.ts' } })
