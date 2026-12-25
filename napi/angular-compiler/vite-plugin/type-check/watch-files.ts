import {
  lstatSync,
  readdirSync,
  realpathSync,
  statSync,
  watch,
  type FSWatcher,
  type Stats,
} from 'node:fs'
import { basename, dirname, join, sep } from 'node:path'

/** A directory that is watched. */
interface Directory {
  watcher: FSWatcher | undefined
  /** The directory itself, whatever links lead to it. */
  real: string
  /**
   * The real directories that links on the path to this one are in. A link back to one of them, or
   * to a directory around it, has no end.
   */
  passed: readonly string[]
}

/**
 * Watches all files in a directory and those below it, also behind links to files and directories.
 *
 * On Linux, `recursive` of `fs.watch` also goes into `node_modules`, however large it is. So there
 * is a watcher for each directory that is not ignored.
 *
 * @param isIgnored whether to leave out files and directories of this name
 * @param onChange is called with the absolute path of a file that was changed, added or removed,
 *   maybe more than once
 * @param onLost is called when files changed and the system does not say which
 */
export function watchFiles(
  root: string,
  isIgnored: (name: string) => boolean,
  onChange: (path: string) => void,
  onLost: () => void,
): { close(): void } {
  /** For a link, the watcher of what it leads to. */
  const files = new Map<string, FSWatcher | undefined>()
  const directories = new Map<string, Directory>()
  const isRecursive = process.platform !== 'linux'

  const start = (directory: string) => {
    const watcher = watch(directory, { recursive: isRecursive }, (_, name) => {
      if (name === null) {
        scan(directory)
        onLost()
      } else if (!name.split(sep).some(isIgnored)) update(join(directory, name))
    })
    // A directory that is removed. The one above it says so too.
    watcher.on('error', () => {})
    return watcher
  }

  /** Watches the directory of a file, as an editor can replace the file with a new one. */
  const startLinked = (link: string, file: string) => {
    const target = basename(file)
    const watcher = watch(dirname(file), (_, name) => {
      if (name === null || name === target) onChange(link)
    })
    watcher.on('error', () => {})
    return watcher
  }

  /** Finds the files of a directory that are not known yet. */
  const scan = (directory: string, isFirst = false) => {
    let entries
    try {
      if (!directories.has(directory) && !enter(directory)) return
      entries = readdirSync(directory, { withFileTypes: true })
    } catch (error) {
      // There can be too many watchers, but not for a directory that was removed in the meantime.
      if (directory !== root && !isReadable(directory)) return
      throw error
    }
    for (const entry of entries) {
      if (isIgnored(entry.name)) continue
      const path = join(directory, entry.name)
      const isDirectory = entry.isSymbolicLink()
        ? statsOf(path)?.isDirectory()
        : entry.isDirectory()
      if (isDirectory) scan(path, isFirst)
      else if (!files.has(path)) {
        add(path, entry.isSymbolicLink())
        if (!isFirst) onChange(path)
      }
    }
  }

  /** Begins to watch a directory. Returns whether to go into it. */
  const enter = (directory: string): boolean => {
    const real = realpathSync.native(directory)
    let passed: readonly string[] = []
    let isLink = false
    if (directory !== root) {
      const parent = directories.get(dirname(directory))
      const realParent = parent?.real ?? realpathSync.native(dirname(directory))
      passed = parent?.passed ?? []
      isLink = join(realParent, basename(directory)) !== real
      if (isLink) passed = [...passed, realParent]
    }
    const isInside = (inner: string) => inner === real || inner.startsWith(real + sep)
    if (isLink && passed.some(isInside)) return false
    const isWatched = isRecursive && directory !== root && !isLink
    const watcher = isWatched ? undefined : start(directory)
    directories.set(directory, { watcher, real, passed })
    return true
  }

  const add = (path: string, isLink: boolean) => {
    const real = isLink ? realOf(path) : undefined
    files.set(path, real === undefined ? undefined : startLinked(path, real))
  }

  const removeFile = (path: string) => {
    files.get(path)?.close()
    return files.delete(path)
  }

  const removeDirectory = (path: string) => {
    if (!directories.has(path)) return
    const isInside = (inner: string) => inner === path || inner.startsWith(path + sep)
    for (const [directory, { watcher }] of directories) {
      if (!isInside(directory)) continue
      watcher?.close()
      directories.delete(directory)
    }
    for (const file of files.keys()) {
      if (isInside(file) && removeFile(file)) onChange(file)
    }
  }

  const update = (path: string) => {
    const stats = statsOf(path)
    if (stats?.isDirectory()) {
      // A file that was there before.
      if (removeFile(path)) onChange(path)
      const known = directories.get(path)
      // A link that leads somewhere else now.
      if (known !== undefined && realOf(path) !== known.real) removeDirectory(path)
      return scan(path)
    }
    removeDirectory(path)
    const wasFile = removeFile(path)
    if (stats) add(path, isLink(path))
    if (stats || wasFile) onChange(path)
  }

  scan(root, true)
  return {
    close() {
      for (const { watcher } of directories.values()) watcher?.close()
      for (const watcher of files.values()) watcher?.close()
    },
  }
}

/** What is at a path, whatever links lead to it. */
function statsOf(path: string): Stats | undefined {
  try {
    return statSync(path, { throwIfNoEntry: false })
  } catch {
    return undefined // a link to itself, or nothing that may be read
  }
}

function isReadable(directory: string): boolean {
  try {
    readdirSync(directory)
    return true
  } catch {
    return false
  }
}

function isLink(path: string): boolean {
  return lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink() ?? false
}

/** The path without links, if there is something at it. */
function realOf(path: string): string | undefined {
  try {
    return realpathSync.native(path)
  } catch {
    return undefined
  }
}
