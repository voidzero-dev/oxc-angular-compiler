import type { Stats } from 'node:fs'

import { idOf, isForbidden, isMissing } from './file-system.ts'
import { followSharedStream, type Watch, type Watcher } from './shared-stream.ts'

/** A directory that is watched. */
export interface Watched {
  /** Its path and which directory it is, as there can be another one at the path later. */
  id: string
  watcher: Watcher
}

/** Is called with the name of what has changed in a directory, if the system says it. */
export type OnEvent = (event: string, name: string | null) => void

export interface Watchers {
  /**
   * Watches a directory, if `previous` is not that. Returns nothing if there is no directory, or if
   * it may not be watched.
   */
  start(
    directory: string,
    stats: Stats,
    recursive: boolean,
    onEvent: OnEvent,
    previous: Watched | undefined,
  ): Watched | undefined
  stop(watched: Watched | undefined): void
  close(): void
}

/**
 * The watchers of directories.
 *
 * On macOS, nothing is told for a moment after a watcher was started or closed. Looks for changes
 * when that is over.
 *
 * @param look finds what has changed and was not told
 */
export function createWatchers(
  watch: Watch,
  platform: NodeJS.Platform,
  look: () => void,
): Watchers {
  const open = new Set<Watcher>()
  const stream = platform === 'darwin' ? followSharedStream(watch, look) : undefined
  let isClosed = false

  const start: Watchers['start'] = (directory, stats, recursive, onEvent, previous) => {
    if (isClosed) return undefined
    // On macOS, a watcher is told of whatever is at its path.
    const id = stream ? directory : `${directory} ${idOf(stats)}`
    if (previous?.id === id) return previous
    stop(previous)
    let watcher: Watcher
    try {
      watcher = watch(directory, { recursive }, onEvent)
    } catch (error) {
      if (isMissing(error as Error) || isForbidden(error as Error)) return undefined
      throw error
    }
    // A directory that is removed. The one above it says so too.
    watcher.on('error', () => {})
    open.add(watcher)
    stream?.restarted()
    return { id, watcher }
  }

  const stop: Watchers['stop'] = (watched) => {
    if (watched === undefined || !open.delete(watched.watcher)) return
    watched.watcher.close()
    stream?.restarted()
  }

  return {
    start,
    stop,
    close() {
      isClosed = true
      for (const watcher of open) watcher.close()
      open.clear()
      stream?.close()
    },
  }
}
