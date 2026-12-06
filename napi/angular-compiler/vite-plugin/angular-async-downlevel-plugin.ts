import { existsSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'

import { transformForBrowser } from '#binding'
import type { Plugin } from 'vite'

// Scripts, with an optional Vite query string (`?v=…`). `.cjs`/`.cts` are left out:
// the runtime helpers are ES imports.
const SCRIPT_REGEX = /\.(?:[jt]sx?|m[jt]s)(?:\?.*)?$/
const JSX_EXT_REGEX = /\.[jt]sx$/
const SCRIPT_EXT_REGEX = /\.m?[jt]s$/
const NODE_MODULES_REGEX = /(?:^|[\\/])node_modules[\\/]/

/**
 * Downlevels `async` functions, async generators and `for await` to generators in
 * application code and its dependencies when the app runs zone.js, as the Angular
 * CLI does (esbuild `supported: { 'async-await': false }`, which esbuild applies to
 * every file it bundles, unless the app is zoneless).
 * zone.js cannot patch native `await`, so without this `fakeAsync`/`tick()`
 * cannot drive code that awaits, and change detection after an `await` is not
 * triggered by a zone task.
 *
 * Dependencies are covered where they go through Vite's transform pipeline: in
 * builds, and in dev for packages that are not prebundled. Without it, the code
 * after a native `await` in a package (an `async` method of a library service, say)
 * runs outside the zone: change detection does not follow, and an error thrown
 * there bypasses Angular's `ErrorHandler`.
 *
 * Helpers are imported from `@oxc-project/runtime`, which Vite resolves itself.
 * Server transforms are left native.
 */
export function asyncDownlevelPlugin({
  zoneless,
  sourcemap,
  vendorSourcemap = false,
}: {
  zoneless: boolean | undefined
  sourcemap: boolean
  /** Source maps for `node_modules` files (Angular CLI's `sourceMap.vendor`). Default: false */
  vendorSourcemap?: boolean
}): Plugin {
  let downlevelAsync = false

  return {
    name: '@oxc-angular/vite-downlevel-async',
    // After TypeScript is stripped, and after Vitest hoists `vi.mock()`: downleveled
    // earlier, an async mock factory becomes an eager `_asyncToGenerator(...)` call
    // that the hoisting would move above the helper's import. A plugin-level
    // `post`, not a hook-level one, so it still runs before `vite:import-analysis`,
    // which resolves the helper imports for the dev server.
    enforce: 'post',
    configResolved(config) {
      downlevelAsync = !(zoneless ?? !isZoneJsInstalled(config.root))
    },
    transform: {
      filter: {
        id: SCRIPT_REGEX,
        code: /\basync\b/,
      },
      async handler(code, id, options) {
        if (!downlevelAsync || options?.ssr) return

        const path = id.replace(/\?.*$/, '')
        const inPackage = NODE_MODULES_REGEX.test(path)
        // In a package, JavaScript only: TypeScript there is already stripped, and
        // must not be read as TypeScript again. In the app, modules with a query are
        // not scripts of the app.
        if (inPackage ? !/\.m?js$/.test(path) : path !== id) return

        // The code is JavaScript by now: name it so, or it would be stripped as
        // TypeScript a second time, under Angular's class-field semantics. `.mjs`,
        // because Vite serves it as a module: as `.js`, a file without `import` or
        // `export` would get its helpers through `require()`. `.jsx` keeps parsing
        // JSX that Vite was told to preserve. A package file keeps its own extension:
        // as `.js`, oxc tells an ES module from a CommonJS script, which gets its
        // helpers through `require()`.
        const filename = inPackage
          ? path
          : JSX_EXT_REGEX.test(id)
            ? id.replace(JSX_EXT_REGEX, '.jsx')
            : id.replace(SCRIPT_EXT_REGEX, '.mjs')
        const result = await transformForBrowser(code, filename, {
          downlevelAsync: true,
          sourcemap: sourcemap && (!inPackage || vendorSourcemap),
        })
        if (result.errors.length > 0) {
          this.error(result.errors.map((error) => error.message).join('\n'))
        }
        return { code: result.code, map: result.map ?? null }
      },
    },
  }
}

/**
 * Without an explicit `zoneless`, an app that has zone.js installed is taken to use it. Looked up
 * in `node_modules` rather than with `require.resolve`, which also follows `NODE_PATH` (set by
 * pnpm to its hoisted store).
 */
function isZoneJsInstalled(root: string): boolean {
  if (process.versions['pnp']) {
    try {
      createRequire(join(root, 'package.json')).resolve('zone.js/package.json')
      return true
    } catch {
      return false
    }
  }
  for (let dir = root; ; dir = dirname(dir)) {
    if (existsSync(join(dir, 'node_modules/zone.js/package.json'))) return true
    if (dirname(dir) === dir) return false
  }
}
