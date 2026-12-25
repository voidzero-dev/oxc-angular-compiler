import { existsSync, readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { basename, dirname, join } from 'node:path'

export type PackageJson = Record<string, unknown>

/** The `package.json` `file`, or `undefined` when it cannot be read. It may have a byte order mark. */
export function readPackageJson(file: string): PackageJson | undefined {
  try {
    const text = readFileSync(file, 'utf-8')
    const json: unknown = JSON.parse(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text)
    return typeof json === 'object' && json !== null ? (json as PackageJson) : undefined
  } catch {
    return undefined
  }
}

/**
 * The `package.json` of the package `name` in the nearest `node_modules` from
 * `fromDir` (an absolute path) up, as ESM resolves a bare import: unlike
 * `require.resolve`, not from `NODE_PATH`, which pnpm sets to its hoisted store
 * for the scripts it runs.
 */
export function findPackageJson(name: string, fromDir: string): string | undefined {
  for (let dir = fromDir; ; dir = dirname(dir)) {
    if (basename(dir) !== 'node_modules') {
      const file = join(dir, 'node_modules', name, 'package.json')
      if (existsSync(file)) return file
    }
    if (dirname(dir) === dir) return undefined
  }
}

/** As `findPackageJson`, also in a project of Yarn's Plug'n'Play, which has no `node_modules`. */
export function findInstalledPackageJson(name: string, root: string): string | undefined {
  if (!process.versions['pnp']) return findPackageJson(name, root)
  try {
    return createRequire(join(root, 'package.json')).resolve(`${name}/package.json`)
  } catch {
    return undefined
  }
}
