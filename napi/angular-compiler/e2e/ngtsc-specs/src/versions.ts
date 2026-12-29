import type { TransformOptions } from '@oxc-angular/vite/api'

/** The version in the submodule's sources, where its release process fills in the real one. */
export const PLACEHOLDER_VERSION = '0.0.0-PLACEHOLDER'

/** The version the submodule is at. Its prerelease tag matters: Oxc compiles like that version. */
export const ANGULAR_VERSION = process.env.OXC_SPECS_ANGULAR_VERSION!

/** The version in Oxc's partial output, which has no prerelease tag. */
export const PRINTED_VERSION = ANGULAR_VERSION.replace(/-.*/, '')

export function parseVersion(version: string): NonNullable<TransformOptions['angularVersion']> {
  const [, major, minor, patch, prerelease] = /^(\d+)\.(\d+)\.(\d+)(?:-(.+))?$/.exec(version)!
  return {
    major: Number(major),
    minor: Number(minor),
    patch: Number(patch),
    ...(prerelease && { prerelease }),
  }
}
