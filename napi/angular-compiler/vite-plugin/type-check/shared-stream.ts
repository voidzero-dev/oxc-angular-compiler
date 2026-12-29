import { mkdirSync, mkdtempSync, rmdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

/** Watches a directory, as `watch` of `node:fs` does. */
export type Watch = (
  directory: string,
  options: { recursive: boolean },
  listener: (event: string, name: string | null) => void,
) => Watcher

export interface Watcher {
  on(event: 'error', listener: (error: Error) => void): unknown
  close(): void
}

/** How many milliseconds to wait for an event at first. Each time after that is twice as long. */
const FIRST_WAIT = 10
const LONGEST_WAIT = 60_000
/** After waiting this long in vain, the stream may run all the same. */
const PATIENCE = 500

/**
 * On macOS, all watchers of a process share one stream of events. When one of them is started or
 * closed, another thread stops the stream and starts a new one, which tells only of what happens
 * from then on (`uv__fsevents_reschedule` of libuv). So what changes in between is never told, nor
 * is what the old stream had not told yet.
 *
 * This finds out when the stream runs again. It starts one more watcher after all others, that of a
 * temporary directory. When this one is told of something, the others are told of theirs too.
 *
 * @param onRunning is called when the stream runs again. As long as that is not known, because
 *   there is no temporary directory for example, it is called after a second, and then less often.
 */
export function followSharedStream(
  watch: Watch,
  onRunning: () => void,
): {
  /** To be called when a watcher was started or closed. Several times in one turn are like one. */
  restarted(): void
  close(): void
} {
  let immediate: NodeJS.Immediate | undefined
  let timer: NodeJS.Timeout | undefined
  /** The temporary directory, until its watcher is told of something. */
  let directory: string | undefined
  /** The watcher of the last one. It is not closed before the next one, as that is a restart too. */
  let watcher: Watcher | undefined

  const stop = () => {
    clearImmediate(immediate)
    clearTimeout(timer)
    if (directory === undefined) return
    try {
      rmSync(directory, { recursive: true, force: true, maxRetries: 5 })
    } catch {
      // It stays there, and is empty.
    }
    directory = undefined
  }

  const start = () => {
    const previous = watcher
    try {
      const own = mkdtempSync(join(tmpdir(), 'oxc-ngc-'))
      directory = own
      watcher = watch(own, { recursive: false }, () => {
        if (directory !== own) return
        stop()
        onRunning()
      })
      watcher.on('error', () => {})
      const old = previous ?? watch(own, { recursive: false }, () => {})
      // libuv waits here until the old stream is gone, which would tell of the temporary directory
      // too if that is in one that is watched.
      old.close()
    } catch {
      // There can be no temporary directory, or no watcher of it.
    }
    wait(FIRST_WAIT)
  }

  const wait = (time: number) => {
    if (directory !== undefined) touch(directory)
    timer = setTimeout(() => {
      // The stream may have been started after the last time.
      wait(Math.min(2 * time, LONGEST_WAIT))
      if (time >= PATIENCE) onRunning()
    }, time)
  }

  return {
    restarted() {
      stop()
      immediate = setImmediate(start)
    },
    close() {
      stop()
      watcher?.close()
    },
  }
}

/** Does something in a directory that is told, but leaves nothing there. */
function touch(directory: string) {
  try {
    const inner = join(directory, 'touch')
    mkdirSync(inner)
    rmdirSync(inner)
  } catch {
    // Somebody has removed the directory.
  }
}
