import {
  lstatSync,
  readdirSync,
  realpathSync,
  statSync,
  watch as watchDirectory,
  type Stats,
} from 'node:fs'
import { basename, dirname, join, sep } from 'node:path'

import { followSharedStream, type Watch, type Watcher } from './shared-stream.ts'

/** A directory that is watched. */
interface Directory {
  watcher: Watcher | undefined
  /** The directory itself, whatever links lead to it. */
  real: string
  /**
   * The real directories that links on the path to this one are in. A link back to one of them, or
   * to a directory around it, has no end.
   */
  passed: readonly string[]
}

/** A file that is known. */
interface File {
  /** For a link, the file that it leads to, if there is one, and the watcher of that. */
  real: string | undefined
  watcher: Watcher | undefined
  /** What it was like when it was last looked at, if not every change is told. */
  stamp: string | undefined
}

/**
 * Watches all files in a directory and those below it, also behind links to files and directories.
 *
 * On Linux, `recursive` of `fs.watch` also goes into `node_modules`, however large it is. So there
 * is a watcher for each directory that is not ignored.
 *
 * On macOS, nothing is told for a moment after a watcher was started or closed. When that is over,
 * all files are compared with what is known of them.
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
  {
    platform = process.platform,
    watch = watchDirectory,
  }: { platform?: NodeJS.Platform; watch?: Watch } = {},
): { close(): void } {
  const files = new Map<string, File>()
  const directories = new Map<string, Directory>()
  const isRecursive = platform !== 'linux'
  const stream = platform === 'darwin' ? followSharedStream(watch, () => look()) : undefined
  let isClosed = false

  const open = (directory: string, recursive: boolean, onEvent: (name: string | null) => void) => {
    if (isClosed) return undefined
    const watcher = watch(directory, { recursive }, (_, name) => onEvent(name))
    // A directory that is removed. The one above it says so too.
    watcher.on('error', () => {})
    stream?.restarted()
    return watcher
  }

  const close = (watcher: Watcher | undefined) => {
    if (watcher === undefined) return
    watcher.close()
    stream?.restarted()
  }

  const report = (path: string) => {
    if (!isClosed) onChange(path)
  }

  const start = (directory: string) =>
    open(directory, isRecursive, (name) => {
      if (name === null) {
        scan(directory)
        onLost()
      } else if (!name.split(sep).some(isIgnored)) update(join(directory, name))
    })

  /** Watches the directory of a file, as an editor can replace the file with a new one. */
  const startLinked = (link: string, real: string) => {
    const target = basename(real)
    return open(dirname(real), false, (name) => {
      if (name === null || name === target) changeTarget(link)
    })
  }

  /** The file that a link leads to was changed or removed. If it comes back, that is told too. */
  const changeTarget = (link: string) => {
    const file = files.get(link)
    if (file && stream) file.stamp = stampOf(statsOf(link))
    report(link)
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
        if (!isFirst) report(path)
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
    const known = files.get(path)
    const real = isLink ? realOf(path) : undefined
    let watcher = known?.watcher
    // The stream does not have to stop for a link that leads to the same place. On other systems,
    // nothing is lost with a new watcher, and an old one may be that of a directory that is gone.
    if (!stream || real !== known?.real) {
      close(watcher)
      watcher = real === undefined ? undefined : startLinked(path, real)
    }
    files.set(path, { real, watcher, stamp: stream && stampOf(statsOf(path)) })
  }

  const removeFile = (path: string) => {
    close(files.get(path)?.watcher)
    return files.delete(path)
  }

  const removeDirectory = (path: string) => {
    if (!directories.has(path)) return
    const isInside = (inner: string) => inner === path || inner.startsWith(path + sep)
    for (const [directory, { watcher }] of directories) {
      if (!isInside(directory)) continue
      close(watcher)
      directories.delete(directory)
    }
    for (const file of files.keys()) {
      if (isInside(file) && removeFile(file)) report(file)
    }
  }

  const update = (path: string) => {
    const stats = statsOf(path)
    if (stats?.isDirectory()) {
      // A file that was there before.
      if (removeFile(path)) report(path)
      const known = directories.get(path)
      // A link that leads somewhere else now.
      if (known !== undefined && realOf(path) !== known.real) removeDirectory(path)
      return scan(path)
    }
    removeDirectory(path)
    const wasFile = files.has(path)
    if (stats) add(path, isLink(path))
    else removeFile(path)
    if (stats || wasFile) report(path)
  }

  /** Finds what has changed and was not told. */
  const look = () => {
    for (const [path, { real }] of directories) {
      const isThere = statsOf(path)?.isDirectory() && realOf(path) === real
      if (path !== root && !isThere) removeDirectory(path)
    }
    for (const [path, { real, stamp }] of files) {
      const stats = statsOf(path)
      const isElsewhere = stats && real !== undefined && realOf(path) !== real
      if (stampOf(stats) === stamp && !isElsewhere) continue
      if (stats === undefined && isLink(path)) changeTarget(path)
      else update(path)
    }
    if (isReadable(root)) scan(root)
  }

  scan(root, true)
  return {
    close() {
      isClosed = true
      for (const { watcher } of [...directories.values(), ...files.values()]) watcher?.close()
      directories.clear()
      files.clear()
      stream?.close()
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

/** What is different after each change of a file. */
function stampOf(stats: Stats | undefined): string | undefined {
  return stats && `${stats.ino} ${stats.size} ${stats.mtimeMs} ${stats.ctimeMs}`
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
  try {
    return lstatSync(path).isSymbolicLink()
  } catch {
    return false // nothing is there, or a directory above it became a file
  }
}

/** The path without links, if there is something at it. */
function realOf(path: string): string | undefined {
  try {
    return realpathSync.native(path)
  } catch {
    return undefined
  }
}
