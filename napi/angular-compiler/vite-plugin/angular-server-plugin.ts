import { realpathSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'

import type { EnvironmentOptions, Plugin } from 'vite'

import { findPackageJson, readPackageJson } from './utils/package-json.js'

// The configs with a warning of `external`, by what Vite resolves them from: `vite build --app` does
// that again for each environment.
const warnedOfExternal = new WeakSet<object>()

/**
 * Sets up the environments whose modules run on a server (SSR), in dev and in builds, like the
 * Angular CLI does:
 * - `ngServerMode` is `true`. `@angular/core` then does not look for a `window`: with client
 *   hydration, that error would end the process.
 * - Angular packages are not external. Node.js would load them as they are published, partially
 *   compiled, and the defines do not reach an external package. The CLI bundles all packages. Here
 *   others stay external, as Vite cannot run CommonJS modules itself.
 *
 * An `external` entry of the user wins, with a warning if it is one of these packages.
 *
 * A library (`partial`) leaves its packages to the app that uses it, and its build `ngServerMode`,
 * too.
 *
 * Not for tests: Vitest runs all of them in such environments, those of client code as well, and
 * `resolve.noExternal` is its `server.deps.inline`, too.
 */
export function serverEnvironmentPlugin({ partial }: { partial: boolean }): Plugin {
  let isTest = false
  let packages: () => string[]

  return {
    name: '@oxc-angular/vite-server',
    apply: partial ? 'serve' : undefined,
    config({ root = '', plugins }) {
      isTest = hasVitestPlugin(plugins)
      let found: string[] | undefined
      packages = () => (found ??= angularPackages(resolve(root)))
    },
    configEnvironment(name, options) {
      if (isTest || !isServerEnvironment(name, options)) return
      const { resolve: resolveOptions } = options
      return {
        define: { ngServerMode: 'true' },
        // Vite makes nothing external, or the user everything.
        ...(!partial &&
          typeof resolveOptions?.noExternal !== 'boolean' &&
          resolveOptions?.external !== true && { resolve: { noExternal: packages() } }),
      }
    },
    configResolved({ environments, logger, inlineConfig }) {
      if (isTest || partial || warnedOfExternal.has(inlineConfig)) return
      for (const [name, options] of Object.entries(environments)) {
        const { external } = options.resolve
        if (!isServerEnvironment(name, options) || !Array.isArray(external) || !external.length) {
          continue
        }
        // Also one of its files, such as `@angular/common/http`.
        const unlinked = external.filter((id) =>
          packages().some((used) => id === used || id.startsWith(`${used}/`)),
        )
        if (!unlinked.length) continue
        warnedOfExternal.add(inlineConfig)
        logger.warn(
          `The \`external\` packages of the environment \`${name}\` contain ${unlinked.join(', ')}. ` +
            'Node.js loads them as they are published, so the server fails with "needs to be ' +
            'compiled using the JIT compiler", or with a second copy of Angular. Remove them: ' +
            'Angular and the packages that depend on it belong in the bundle.',
        )
      }
    },
  }
}

export function isServerEnvironment(name: string, { consumer }: EnvironmentOptions): boolean {
  // Vite's default when `consumer` is not set.
  return (consumer ?? (name === 'client' ? 'client' : 'server')) === 'server'
}

export function hasVitestPlugin(plugins: unknown): boolean {
  if (Array.isArray(plugins)) return plugins.some(hasVitestPlugin)
  const name = (plugins as { name?: unknown } | null | undefined)?.name
  return typeof name === 'string' && /^vitest(?::|$)/.test(name)
}

type Dependencies = Partial<
  Record<
    'dependencies' | 'devDependencies' | 'optionalDependencies' | 'peerDependencies',
    Record<string, string>
  >
>

/**
 * The names of the installed packages that use `@angular/core`, and itself, which the project at
 * `root` or another one of them depends on. All of them: two copies of `@angular/core`, one of Vite
 * and one of Node.js, do not work together.
 */
export function angularPackages(root: string): string[] {
  const names = new Set<string>()
  const seen = new Set<string>()

  function visit(dir: string, json: Dependencies | undefined, isProject = false): void {
    const { dependencies, devDependencies, optionalDependencies, peerDependencies } = json ?? {}
    for (const name of Object.keys({
      ...dependencies,
      ...optionalDependencies,
      ...peerDependencies,
      ...(isProject && devDependencies),
    })) {
      if (seen.has(name)) continue
      const file = findPackageJson(name, dir)
      if (!file) continue
      seen.add(name)
      const used: Dependencies | undefined = readPackageJson(file)
      const usesAngular =
        name === '@angular/core' ||
        used?.dependencies?.['@angular/core'] !== undefined ||
        used?.peerDependencies?.['@angular/core'] !== undefined
      if (usesAngular) names.add(name)
      // The dependencies of a package of pnpm are next to where it is.
      const realDir = dirname(realpathSync(file))
      // A linked package of the workspace may name Angular in its `devDependencies`, or not at all.
      const isLinked = !/[\\/]node_modules[\\/]/.test(realDir)
      if (usesAngular || isLinked) visit(realDir, used, isLinked)
    }
  }

  // An app of a workspace may leave its dependencies to the `package.json` of the workspace.
  for (let dir = root; ; dir = dirname(dir)) {
    visit(dir, readPackageJson(join(dir, 'package.json')), true)
    if (dirname(dir) === dir) return [...names]
  }
}
