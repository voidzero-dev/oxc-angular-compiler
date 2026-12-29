import type { Environment } from 'vite'

/**
 * Whether the source map a `transform` hook returns is read. A Vite build that
 * writes no source maps drops it, after JavaScript and the bundler parsed it,
 * and Vite itself makes none there. The dev server always serves one.
 */
export function readsSourcemap({ environment }: { environment?: Environment }): boolean {
  const config = environment?.config
  if (config?.command !== 'build') return true
  const { sourcemap, rolldownOptions } = config.build
  return !!sourcemap || [rolldownOptions?.output].flat().some((output) => output?.sourcemap)
}
