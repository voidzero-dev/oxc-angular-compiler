import { lstatSync, readdirSync, realpathSync } from 'node:fs'
import { basename, join, sep } from 'node:path'

import { onTestFinished } from 'vitest'

import type { Watch, Watcher } from '../vite-plugin/type-check/shared-stream.js'

interface Entry {
  /** What is different after each change of a file. */
  stamp: string
  /** For a directory, when something was last created or removed in it. */
  touched: number | undefined
}

interface Handle {
  directory: string
  real: string
  recursive: boolean
  listener: (event: string, name: string | null) => void
}

const isBelow = (path: string, directory: string) => path.startsWith(directory + sep)

/**
 * `watch` of `node:fs` as it is on macOS, on real files and on any system. As in
 * `src/unix/fsevents.c` of libuv, all watchers of a process share one stream of events:
 *
 * - After a watcher was started, the stream goes on for a moment, and tells the new one too. Then
 *   it stops, and another one is started.
 * - When a watcher is closed, it stops at once.
 * - A stream tells only of what happened since it was started. What it has not told of when it
 *   stops is lost.
 *
 * `tick` is what happens next. Unless it `isManual`, that goes on by itself.
 */
export class SharedStream {
  readonly watchers = new Set<Handle>()
  /** Every start of a watcher. */
  readonly started: string[] = []
  /** Whether a stream that was stopped stays so. */
  isHeld = false
  isManual = false
  /** Is called once, just before the stream stops. */
  onStop: (() => void) | undefined
  /** What the stream has told of, if there is one, and the directories that it is of. */
  #told: Map<string, Entry> | undefined
  #roots: string[] = []
  #isEnding = false

  constructor() {
    const timer = setInterval(() => this.isManual || this.tick(), 5)
    onTestFinished(() => clearInterval(timer))
  }

  get isRunning(): boolean {
    return this.#told !== undefined && !this.#isEnding
  }

  get isStopped(): boolean {
    return this.#told === undefined
  }

  readonly watch: Watch = (directory, { recursive }, listener) => {
    const handle = { directory, real: realpathSync.native(directory), recursive, listener }
    this.watchers.add(handle)
    this.started.push(directory)
    this.#isEnding = this.#told !== undefined
    const watcher: Watcher = {
      on: () => watcher,
      close: () => {
        if (this.watchers.delete(handle)) this.#stop()
      },
    }
    return watcher
  }

  tick() {
    if (this.#told === undefined) {
      if (this.isHeld || this.watchers.size === 0) return
      this.#roots = [...this.watchers].map(({ real }) => real)
      this.#told = this.#read()
      return
    }
    const now = this.#read()
    const changed = changesBetween(this.#told, now)
    this.#told = now
    // Each watcher has its own list of what it is told, which stays if another one is closed.
    const handles = [...this.watchers]
    for (const handle of handles) {
      for (const path of changed) {
        const name = path === handle.real ? basename(path) : path.slice(handle.real.length + 1)
        const isInside = path === handle.real || isBelow(path, handle.real)
        if (!isInside || (!handle.recursive && name.includes(sep))) continue
        if (this.watchers.has(handle)) handle.listener('rename', name)
      }
    }
    if (this.#isEnding) this.#stop()
  }

  /** Whether the next `tick` tells of something in a directory. */
  hasNewsOf(directory: string): boolean {
    const real = realpathSync.native(directory)
    if (this.#told === undefined) return false
    return changesBetween(this.#told, this.#read()).some((path) => isBelow(path, real))
  }

  #stop() {
    if (this.#told === undefined) return
    const { onStop } = this
    this.onStop = undefined
    onStop?.()
    this.#told = undefined
    this.#isEnding = false
  }

  #read(): Map<string, Entry> {
    const entries = new Map<string, Entry>()
    const read = (path: string) => {
      if (entries.has(path)) return
      let stats
      try {
        stats = lstatSync(path)
      } catch {
        return // a directory that is watched is gone
      }
      const { ino, size, mtimeMs, ctimeMs } = stats
      const isDirectory = stats.isDirectory()
      entries.set(path, {
        stamp: isDirectory ? `${ino}` : `${ino} ${size} ${mtimeMs} ${ctimeMs}`,
        touched: isDirectory ? mtimeMs : undefined,
      })
      if (isDirectory) for (const name of readdirSync(path)) read(join(path, name))
    }
    for (const root of this.#roots) read(root)
    return entries
  }
}

function changesBetween(before: Map<string, Entry>, now: Map<string, Entry>): string[] {
  const paths = new Set([...before.keys(), ...now.keys()])
  const changed = [...paths].filter((path) => before.get(path)?.stamp !== now.get(path)?.stamp)
  for (const [path, { touched }] of now) {
    if (touched === undefined || !before.has(path) || before.get(path)!.touched === touched)
      continue
    // Something was created and is gone already.
    if (!changed.some((other) => isBelow(other, path))) changed.push(join(path, 'gone'))
  }
  return changed
}
