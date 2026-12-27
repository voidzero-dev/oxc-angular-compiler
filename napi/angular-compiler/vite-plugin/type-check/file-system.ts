import { lstatSync, readlinkSync, realpathSync, statSync, type Stats } from 'node:fs'
import { sep } from 'node:path'

/** What is at a path itself. */
export function lstatOf(path: string): Stats | undefined {
  try {
    return lstatSync(path, { throwIfNoEntry: false })
  } catch {
    return undefined // nothing that may be read
  }
}

/** What is at a path, whatever links lead to it. */
export function statsOf(path: string): Stats | undefined {
  try {
    return statSync(path, { throwIfNoEntry: false })
  } catch {
    return undefined // a link to itself, or nothing that may be read
  }
}

/** Where a link leads, as it is written. */
export function targetOf(link: string): string | undefined {
  try {
    return readlinkSync(link)
  } catch {
    return undefined
  }
}

/** The path without links, if there is something at it. */
export function realOf(path: string): string | undefined {
  try {
    return realpathSync.native(path)
  } catch {
    return undefined
  }
}

/** Which directory it is, whatever its path is. The number alone can be that of an older one. */
export function idOf({ dev, ino, birthtimeMs }: Stats): string {
  return `${dev} ${ino} ${birthtimeMs}`
}

/** What is different after each change of a file. */
export function stampOf({ ino, size, mtimeMs, ctimeMs }: Stats): string {
  return `${ino} ${size} ${mtimeMs} ${ctimeMs}`
}

/** Whether a path is that of a directory, or of something below it. */
export function isIn(path: string, directory: string): boolean {
  return (
    path === directory || path.startsWith(directory.endsWith(sep) ? directory : directory + sep)
  )
}

export const isMissing = ({ code }: NodeJS.ErrnoException) =>
  code === 'ENOENT' || code === 'ENOTDIR'

export const isForbidden = ({ code }: NodeJS.ErrnoException) =>
  code === 'EACCES' || code === 'EPERM'
