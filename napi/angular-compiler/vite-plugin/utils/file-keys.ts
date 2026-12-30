import { basename, dirname, join } from 'node:path'

import { stampOf, statsOf } from '../type-check/file-system.js'
import { pathKey } from './case-sensitive.js'
import { realPathOrSelf } from './dts.js'

/** What is different after each change of a file, if there is one. */
export function fileStamp(file: string): string | undefined {
  const stats = statsOf(file)
  return stats && stampOf(stats)
}

/** The same for each directory that is `directory`, and what the keys of its files start with. */
export const directoryKey = (directory: string) => pathKey(join(realPathOrSelf(directory), '/'))

/**
 * A function that tells files by any path that leads to them: that of a tsconfig or a linked package
 * can be another one than Vite's. It asks the disk once for each directory.
 */
export function fileKeys(): (file: string) => string {
  const keys = new Map<string, string>()
  return (file) => {
    const directory = dirname(file)
    let key = keys.get(directory)
    if (key === undefined) keys.set(directory, (key = directoryKey(directory)))
    return key + pathKey(basename(file))
  }
}
