import { followSharedStream, type Watch, type Watcher } from './shared-stream.ts'

/** A directory that is watched. */
export interface Watched {
  directory: string
  watcher: Watcher
}

/** Is called with the name of what has changed in a directory, if the system says it. */
export type OnEvent = (event: string, name: string | null) => void

export interface Watchers {
  /** Watches a directory, if `previous` is not that. */
  start(
    directory: string,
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

  const start: Watchers['start'] = (directory, recursive, onEvent, previous) => {
    if (isClosed) return undefined
    if (previous?.directory === directory) return previous
    const watcher = watch(directory, { recursive }, onEvent)
    // A directory that is removed. The one above it says so too.
    watcher.on('error', () => {})
    open.add(watcher)
    stream?.restarted()
    stop(previous)
    return { directory, watcher }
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
