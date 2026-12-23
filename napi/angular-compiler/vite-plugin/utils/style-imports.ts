import type { ResolvedConfig } from 'vite'

/**
 * Lets the Sass, Less and CSS imports of `config` find files that are created
 * later, and not find deleted ones. Vite resolves them with resolvers that it
 * makes once with `config.createResolver`, remembers what they (did not) find and
 * does not tell them about the files that its watcher sees. Returns what to call
 * after a file was created or deleted.
 */
export function renewStyleImports(config: ResolvedConfig): () => void {
  let version = 0
  const { createResolver } = config
  // Vite calls it for plugins that replace it: "Some projects like Astro were
  // overriding config.createResolver to add a custom alias plugin."
  ;(config as { createResolver?: typeof createResolver }).createResolver = (options) => {
    let made = version
    let resolve = createResolver.call(config, options)
    return (...args) => {
      if (made !== version) {
        made = version
        resolve = createResolver.call(config, options)
      }
      return resolve(...args)
    }
  }
  return () => {
    version++
  }
}
