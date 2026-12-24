import { readdirSync, statSync, watch, type FSWatcher } from 'node:fs'
import { join, sep } from 'node:path'

export type Change = 'changed' | 'added' | 'removed'

/**
 * Watches all files in a directory and those below it.
 *
 * On Linux, `recursive` of `fs.watch` also goes into `node_modules`, however large it is. So there
 * is a watcher for each directory that is not ignored. Links to directories are not followed.
 *
 * @param isIgnored whether to leave out files and directories of this name
 * @param onChange is called with the absolute path of a file, maybe more than once for a change
 * @param onLost is called when files changed and the system does not say which
 */
export function watchFiles(
  root: string,
  isIgnored: (name: string) => boolean,
  onChange: (path: string, change: Change) => void,
  onLost: () => void,
): { close(): void } {
  const files = new Set<string>()
  const directories = new Map<string, FSWatcher | undefined>()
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

  /** Finds the files of a directory that are not known yet. */
  const scan = (directory: string, isFirst = false) => {
    if (!directories.has(directory)) {
      const isWatched = isRecursive && directory !== root
      directories.set(directory, isWatched ? undefined : start(directory))
    }
    let entries
    try {
      entries = readdirSync(directory, { withFileTypes: true })
    } catch {
      return // removed in the meantime
    }
    for (const entry of entries) {
      if (isIgnored(entry.name)) continue
      const path = join(directory, entry.name)
      if (entry.isDirectory()) scan(path, isFirst)
      else if (!files.has(path)) {
        files.add(path)
        if (!isFirst) onChange(path, 'added')
      }
    }
  }

  const update = (path: string) => {
    const stats = statSync(path, { throwIfNoEntry: false })
    if (stats?.isDirectory()) return scan(path)
    if (stats) {
      onChange(path, files.has(path) ? 'changed' : 'added')
      files.add(path)
      return
    }
    if (files.delete(path)) onChange(path, 'removed')
    if (!directories.has(path)) return
    const isInside = (inner: string) => inner === path || inner.startsWith(path + sep)
    for (const [directory, watcher] of directories) {
      if (!isInside(directory)) continue
      watcher?.close()
      directories.delete(directory)
    }
    for (const file of files) {
      if (isInside(file)) update(file)
    }
  }

  scan(root, true)
  return {
    close() {
      for (const watcher of directories.values()) watcher?.close()
    },
  }
}
