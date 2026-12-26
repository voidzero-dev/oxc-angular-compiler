import { lstatSync, readdirSync, realpathSync } from 'node:fs'
import { basename, dirname, join, sep } from 'node:path'

import { onTestFinished } from 'vitest'

import type { Watch, Watcher } from '../vite-plugin/type-check/shared-stream.js'

interface Entry {
  /** What is different after each change of a file, and for each directory. */
  stamp: string
  isDirectory: boolean
  /** When a file was last written, or something was last created or removed in a directory. */
  touched: number
  created: number
  /** For a directory, whether it is known what is in it. */
  isRead: boolean
}

/** What there is at some moment. */
interface Snapshot {
  time: number
  entries: Map<string, Entry>
  /** The paths of the directories, by their stamps. */
  directories: Map<string, string>
}

interface Handle {
  directory: string
  real: string
  recursive: boolean
  listener: (event: string, name: string | null) => void
  onError: ((error: Error) => void) | undefined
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
 * - If a directory was moved, it tells of its old and its new path, and not of what is in it.
 * - If it cannot be started, all watchers fail, and Node.js closes them.
 *
 * `tick` is what happens next. Unless it `isManual`, that goes on by itself.
 */
export class SharedStream {
  readonly watchers = new Set<Handle>()
  /** Every start of a watcher. */
  readonly started: string[] = []
  /** Whether a stream that was stopped stays so. */
  isHeld = false
  /** Whether it cannot be started. */
  isBroken = false
  isManual = false
  /** Is called once, just before the stream stops. */
  onStop: (() => void) | undefined
  /** What the stream has told of, if there is one, and the watchers that it is of. */
  #told: Snapshot | undefined
  #handles: Handle[] = []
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
    const real = realpathSync.native(directory)
    const handle: Handle = { directory, real, recursive, listener, onError: undefined }
    this.watchers.add(handle)
    this.started.push(directory)
    this.#isEnding = this.#told !== undefined
    const watcher: Watcher = {
      on(_, onError) {
        handle.onError = onError
      },
      close: () => {
        if (this.watchers.delete(handle)) this.#stop()
      },
    }
    return watcher
  }

  tick() {
    if (this.#told === undefined) {
      if (this.isHeld || this.watchers.size === 0) return
      this.#handles = [...this.watchers]
      if (this.isBroken) this.#fail()
      else this.#told = this.#read()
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

  #fail() {
    for (const handle of this.#handles) {
      this.watchers.delete(handle)
      const error = new Error('EMFILE: too many open files, watch')
      handle.onError?.(Object.assign(error, { code: 'EMFILE' }))
    }
  }

  #read(): Snapshot {
    const snapshot: Snapshot = { time: Date.now(), entries: new Map(), directories: new Map() }
    const { entries, directories } = snapshot
    const read = (path: string, depth: number) => {
      const known = entries.get(path)
      if (known && (depth === 0 || known.isRead)) return
      let stats
      try {
        stats = lstatSync(path)
      } catch {
        return // a directory that is watched is gone
      }
      const { ino, size, mtimeMs: touched, ctimeMs, birthtimeMs: created } = stats
      const isDirectory = stats.isDirectory()
      const stamp = `${ino} ${isDirectory ? created : `${size} ${touched} ${ctimeMs}`}`
      const isRead = isDirectory && depth > 0
      entries.set(path, { stamp, isDirectory, touched, created, isRead })
      if (isDirectory) directories.set(stamp, path)
      if (isRead) for (const name of readdirSync(path)) read(join(path, name), depth - 1)
    }
    for (const { real, recursive } of this.#handles) read(real, recursive ? Infinity : 1)
    return snapshot
  }
}

function changesBetween(before: Snapshot, now: Snapshot): string[] {
  /** Whether something is at a path in one snapshot only because the directory of it was moved. */
  const isMoved = (path: string, from: Snapshot, to: Snapshot) => {
    const directory = from.entries.get(dirname(path))
    if (directory === undefined) return false
    const other = to.directories.get(directory.stamp)
    if (other === dirname(path)) return false
    // The directory is new, or it was moved from or to where nothing is watched. If it was removed
    // with all that is in it, the system tells of more than this.
    if (other === undefined) return directory.created < before.time
    const isKnown = to.entries.get(other)!.isRead
    const { stamp } = from.entries.get(path)!
    return !isKnown || to.entries.get(join(other, basename(path)))?.stamp === stamp
  }
  const isChanged = (path: string) => {
    const [old, current] = [before.entries.get(path), now.entries.get(path)]
    if (old?.stamp === current?.stamp) return false
    return (old && !isMoved(path, before, now)) || (current && !isMoved(path, now, before))
  }
  const paths = new Set([...before.entries.keys(), ...now.entries.keys()])
  const changed = [...paths].filter(isChanged)
  for (const [path, { isRead, stamp, touched }] of now.entries) {
    const old = before.entries.get(path)
    if (!isRead || !old?.isRead || old.stamp !== stamp || old.touched === touched) continue
    // Something was created and is gone already.
    if (!changed.some((other) => isBelow(other, path))) changed.push(join(path, 'gone'))
  }
  return changed
}
