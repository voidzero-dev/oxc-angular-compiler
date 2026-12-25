import { resolve } from 'node:path'

import type { AngularVersion } from '#binding'

import { findInstalledPackageJson, readPackageJson } from './package-json.js'

/**
 * The version of `@angular/core` installed for the project at `root` (Vite's
 * root), the default of the `angularVersion` option. `undefined` when it isn't found or
 * is a build of Angular's own repository (`0.0.0-...`): the compiler then
 * targets the latest version.
 */
export function installedAngularVersion(root: string): AngularVersion | undefined {
  // A relative `dirname` chain would stop at `.`.
  const file = findInstalledPackageJson('@angular/core', resolve(root))
  return file === undefined ? undefined : parseAngularVersion(readPackageJson(file)?.version)
}

/** `22.1.0-next.3` as an `AngularVersion`; build metadata (`+...`) is dropped. */
export function parseAngularVersion(version: unknown): AngularVersion | undefined {
  if (typeof version !== 'string') return undefined
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+.*)?$/.exec(version.trim())
  if (!match) return undefined
  const [, major, minor, patch, prerelease] = match
  if (Number(major) === 0) return undefined
  return {
    major: Number(major),
    minor: Number(minor),
    patch: Number(patch),
    ...(prerelease ? { prerelease } : {}),
  }
}
