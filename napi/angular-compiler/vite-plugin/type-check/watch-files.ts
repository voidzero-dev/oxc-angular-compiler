import { readdirSync, watch as watchDirectory, type Stats } from 'node:fs'
import { basename, dirname, join, relative, sep } from 'node:path'

import { idOf, isIn, lstatOf, realOf, stampOf, statsOf } from './file-system.ts'
import type { Watch } from './shared-stream.ts'
import { createWatchers, type OnEvent, type Watched } from './watchers.ts'

/** What is known of a path. */
interface Entry {
  /** What the file was like when it was last looked at, if there is one. */
  stamp: string | undefined
  /** If there is a directory instead. */
  directory: Directory | undefined
  /** If it is a link to a file, the directory of that, as an editor can replace the file. */
  target: Watched | undefined
}

interface Directory {
  /** Its path without links, and which directory it is. */
  real: string
  id: string
  /**
   * The real directories that links on the path to this one are in. A link back to one of them, or
   * to a directory around it, has no end.
   */
  passed: readonly string[]
  /** Its own watcher, if it is not watched with the directory that it is in. */
  watched: Watched | undefined
  entries: Map<string, Entry>
}

/** What there is to compare at a path. */
interface Extent {
  /** Whether a file is told of even if it seems to be the same. */
  isNamed: boolean
  /** Whether to look at what was in a directory before, and not only for what is new or gone. */
  isDeep: boolean
}

const ALL_BELOW: Extent = { isNamed: false, isDeep: true }

/**
 * What an event is about. On Windows, that something in a directory was added or removed is told as
 * a change of the directory too.
 */
const extentOf = (event: string): Extent => ({ isNamed: true, isDeep: event !== 'change' })

/** Instead of the stamp of a file that has not been looked at. */
const UNSEEN = 'unseen'

/**
 * Watches all files in a directory and those below it, also behind links to files and directories.
 *
 * There is a tree of what is known. The events only say where to compare it with what is there now.
 * So it does not matter if the system tells of a directory that was moved, but not of what is in
 * it, or if it tells nothing for a while.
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
  {
    platform = process.platform,
    watch = watchDirectory,
  }: { platform?: NodeJS.Platform; watch?: Watch } = {},
): { close(): void } {
  const isRecursive = platform !== 'linux'
  /** What the root is in. Nothing else is known of that. */
  const above: Directory = { real: '', id: '', passed: [], watched: undefined, entries: new Map() }
  /** Where to compare after all events of this moment. */
  const expected = new Map<string, Extent>()
  let immediate: NodeJS.Immediate | undefined
  /** Whether files are compared with their stamps. There is no need if every change is told. */
  const hasStamps = platform === 'darwin'
  let isStarted = false
  let isClosed = false

  const look = () => compare(root, above, ALL_BELOW)
  const watchers = createWatchers(watch, platform, look)

  const report = (path: string) => {
    if (isStarted && !isClosed) onChange(path)
  }

  const expect = (path: string, { isNamed, isDeep }: Extent) => {
    const other = expected.get(path)
    expected.set(path, {
      isNamed: isNamed || other?.isNamed === true,
      isDeep: isDeep || other?.isDeep === true,
    })
    immediate ??= setImmediate(() => {
      immediate = undefined
      const all = [...expected]
      expected.clear()
      for (const [path, extent] of all) update(path, extent)
    })
  }

  /** Compares a path, or the first one above it that is not known to be a directory. */
  const update = (path: string, extent: Extent) => {
    let parent = above
    let current = root
    for (const name of relative(root, path).split(sep)) {
      if (name === '') break // the root itself
      const directory = parent.entries.get(basename(current))?.directory
      if (directory === undefined) return compare(current, parent, ALL_BELOW)
      parent = directory
      current = join(current, name)
    }
    compare(current, parent, extent)
  }

  /** Compares what is known of a path with what is there now, and tells of the differences. */
  const compare = (path: string, parent: Directory, extent: Extent) => {
    if (isClosed) return
    const name = basename(path)
    const known = parent.entries.get(name)
    const found = lstatOf(path)
    if (found === undefined) {
      parent.entries.delete(name)
      if (known) forget(path, known)
      return
    }
    const entry = known ?? { stamp: undefined, directory: undefined, target: undefined }
    parent.entries.set(name, entry)
    const isLink = path === root || found.isSymbolicLink()
    const real = (isLink ? realOf(path) : undefined) ?? join(parent.real, name)
    const passed = isLink && path !== root ? [...parent.passed, parent.real] : parent.passed
    const hasNoEnd = isLink && passed.some((inner) => isIn(inner, real))
    const stats = isLink ? (hasNoEnd ? undefined : statsOf(path)) : found

    const { stamp, directory } = entry
    if (stats?.isDirectory()) {
      entry.stamp = undefined
      if (stamp !== undefined) report(path)
      watchers.stop(entry.target)
      entry.target = undefined
      const id = idOf(stats)
      const isSame = directory?.id === id && directory.real === real
      entry.directory = { watched: undefined, entries: new Map(), ...directory, real, id, passed }
      compareDirectory(path, entry.directory, stats, isLink, extent.isDeep || !isSame)
    } else {
      entry.directory = undefined
      if (directory) forgetDirectory(path, directory)
      const around = isLink && stats ? statsOf(dirname(real)) : undefined
      if (around) {
        const onEvent = targetEventsOf(path, real)
        entry.target = watchers.start(dirname(real), around, false, onEvent, entry.target)
      } else if (!isLink) {
        watchers.stop(entry.target)
        entry.target = undefined
      }
      entry.stamp = stats && stampOf(stats)
      if (entry.stamp !== stamp || (stats && extent.isNamed)) report(path)
    }
  }

  const compareDirectory = (
    path: string,
    directory: Directory,
    stats: Stats,
    isLink: boolean,
    isDeep: boolean,
  ) => {
    const { real, watched, entries } = directory
    // Those that are not found may be gone.
    const names = new Set(entries.keys())
    try {
      if (!isRecursive || isLink) {
        // Watched first, so that nothing is missed.
        const onEvent = eventsOf(path, real)
        directory.watched = watchers.start(real, stats, isRecursive, onEvent, watched)
      }
      for (const found of readdirSync(path, { withFileTypes: true })) {
        const { name } = found
        if (isIgnored(name)) continue
        if (entries.has(name)) {
          if (!isDeep) names.delete(name)
        } else if (hasStamps || !found.isFile()) {
          names.add(name)
        } else {
          entries.set(name, { stamp: UNSEEN, directory: undefined, target: undefined })
          report(join(path, name))
        }
      }
    } catch (error) {
      // There can be too many watchers, but not for a directory that was removed in the meantime.
      if (path === root || isReadable(path)) throw error
    }
    for (const name of names) compare(join(path, name), directory, ALL_BELOW)
  }

  /** What the watcher of a directory calls. */
  const eventsOf =
    (path: string, real: string): OnEvent =>
    (event, name) => {
      if (name === null) {
        expect(path, ALL_BELOW)
        if (!hasStamps) onLost()
        return
      }
      // This is the directory itself, or something in it.
      if (name === basename(real)) expect(path, { isNamed: false, isDeep: false })
      if (!name.split(sep).some(isIgnored)) expect(join(path, name), extentOf(event))
    }

  /** What the watcher of the directory calls that has the target of a link in it. */
  const targetEventsOf =
    (link: string, real: string): OnEvent =>
    (event, name) => {
      if (name === null || name === basename(real)) expect(link, extentOf(event))
    }

  /** Tells of all files that were at a path. */
  const forget = (path: string, { stamp, directory, target }: Entry) => {
    watchers.stop(target)
    if (stamp !== undefined) report(path)
    if (directory) forgetDirectory(path, directory)
  }

  const forgetDirectory = (path: string, { watched, entries }: Directory) => {
    watchers.stop(watched)
    for (const [name, entry] of entries) forget(join(path, name), entry)
  }

  look()
  isStarted = true
  return {
    close() {
      isClosed = true
      clearImmediate(immediate)
      watchers.close()
    },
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
