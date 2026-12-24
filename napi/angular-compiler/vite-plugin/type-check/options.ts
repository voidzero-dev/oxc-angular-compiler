import { dirname } from 'node:path'

import { typeCheckProject, type TypeCheckOptions } from '#binding'

import { installedAngularVersion } from '../utils/angular-version.ts'

/** `options` with the version of Angular that is installed for the project of the tsconfig. */
export function withInstalledAngularVersion(options: TypeCheckOptions): TypeCheckOptions {
  if (options.angularVersion) return options
  // The texts in memory are not needed to find the tsconfig.
  const project = typeCheckProject({ ...options, files: undefined })
  return { ...options, angularVersion: installedAngularVersion(dirname(project)) }
}
