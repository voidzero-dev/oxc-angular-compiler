import type { Stats } from 'node:fs'
import { basename, isAbsolute } from 'node:path'

import { idOf, isMissing, statsOf } from './file-system.ts'
import { followSharedStream, type Watch, type Watcher } from './shared-stream.ts'

/** How many milliseconds to wait before all is looked at and watched again. Later twice as long. */
const FIRST_DELAY = 1000
const LONGEST_DELAY = 10_000

/** A directory that is watched, or that should be. */
export interface Watched {
  /**
   * Its path and which directory it is, as there can be another one at the path later. Empty if it
   * could not be watched or its watcher may have ended, so that this is tried again.
   */
  id: string
  watcher: Watcher | undefined
  /** Why there is no watcher. */
  error: NodeJS.ErrnoException | undefined
}

/**
 * Is called with the name of what has changed in a directory, if the system says it. The directory
 * itself has its own name, like something in it. `isOwn` says whether it can be meant.
 */
export type OnEvent = (event: string, name: string | null, isOwn: boolean) => void

export interface Watchers {
  /** Watches a directory, if `previous` is not that. Returns nothing if there is no directory. */
  start(
    directory: string,
    stats: Stats,
    recursive: boolean,
    onEvent: OnEvent,
    previous: Watched | undefined,
  ): Watched | undefined
  stop(watched: Watched | undefined): void
  /** To be called at each look for what cannot be watched, but should be. */
  fail(error: Error): void
  close(): void
}

/**
 * The watchers of directories. If one fails, looks for changes from time to time, and tries to
 * start it again.
 *
 * On macOS, nothing is told for a moment after a watcher was started or closed. Looks for changes
 * when that is over.
 *
 * @param look finds what has changed and was not told, and calls `start` for all that is watched
 * @param onError is called with the first error, and again if there is one after all was well
 */
export function createWatchers(
  watch: Watch,
  platform: NodeJS.Platform,
  look: () => void,
  onError: (error: Error) => void,
): Watchers {
  const open = new Set<Watcher>()
  const stream = platform === 'darwin' ? followSharedStream(watch, look) : undefined
  let timer: NodeJS.Timeout | undefined
  let delay = FIRST_DELAY
  /** Whether something failed since the last look. */
  let hasFailed = false
  let isRetrying = false
  let isClosed = false

  const start: Watchers['start'] = (directory, stats, recursive, onEvent, previous) => {
    if (isClosed) return undefined
    // On macOS, a watcher is told of whatever is at its path.
    const id = stream ? directory : `${directory} ${idOf(stats)}`
    // One that fails after it was started could do so at once, again and again.
    if (previous?.id === id && (previous.watcher || !isRetrying)) return previous
    const watched: Watched = { id: '', watcher: undefined, error: undefined }
    // A watcher ends with its directory. Another one at the path can have the same id, if the file
    // system does not know when it was made. On Linux, the end is told like that of something in the
    // directory, maybe by the name that it had before it was moved. On Windows, by its whole path,
    // and a name is always that of something in it.
    const ownName = basename(directory)
    const listener = (event: string, name: string | null) => {
      const isWhole = name !== null && isAbsolute(name)
      if (isWhole || (platform === 'linux' && event === 'rename')) watched.id = ''
      if (isWhole) onEvent(event, ownName, true)
      else onEvent(event, name, platform !== 'win32' && name === ownName)
    }
    try {
      const watcher = watch(directory, { recursive }, listener)
      watched.id = id
      watched.watcher = watcher
      open.add(watcher)
      stream?.restarted()
      watcher.on('error', (error) => {
        stop(watched)
        if (statsOf(directory) === undefined) {
          // On Windows, some versions of libuv tell the end of the directory like this.
          watched.id = ''
          onEvent('rename', ownName, true)
          return
        }
        watched.error = error
        onEvent('rename', null, false)
        fail(error)
      })
    } catch (error) {
      watched.error = error as Error
    }
    stop(previous)
    return watched.error && isMissing(watched.error) ? undefined : watched
  }

  const stop: Watchers['stop'] = (watched) => {
    const watcher = watched?.watcher
    if (watcher === undefined || isClosed) return
    watched!.watcher = undefined
    open.delete(watcher)
    watcher.close()
    stream?.restarted()
  }

  const fail = (error: Error) => {
    if (isClosed) return
    hasFailed = true
    if (timer !== undefined) return
    timer = setTimeout(retry, delay)
    onError(error)
  }

  const retry = () => {
    if (!hasFailed) {
      timer = undefined
      delay = FIRST_DELAY
      return
    }
    hasFailed = false
    isRetrying = true
    look()
    isRetrying = false
    // On macOS, it is only told later that this has failed too.
    delay = Math.min(2 * delay, LONGEST_DELAY)
    if (!isClosed) timer = setTimeout(retry, delay)
  }

  return {
    start,
    stop,
    fail,
    close() {
      isClosed = true
      clearTimeout(timer)
      for (const watcher of open) watcher.close()
      open.clear()
      stream?.close()
    },
  }
}
