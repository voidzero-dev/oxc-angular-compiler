import { readdirSync } from 'node:fs'
import { normalize } from 'node:path'

import { normalizePath } from 'vite'

import { foldCase } from './case-sensitive.js'

/** Vite has two modules for a script that is imported by two names. */
const SCRIPT_REGEX = /\.[cm]?[jt]sx?$/

interface Watcher {
  on(event: string, listener: (file: string) => void): unknown
  emit?(event: string, file: string): unknown
}

/** The same for all names of a file on a disk that ignores case. */
function keyOf(file: string): string {
  // Those of macOS take an `é` of one character for one of two, too.
  return foldCase(process.platform === 'darwin' ? file.normalize() : file)
}

/**
 * The files that code names in another case than the disk, if that ignores case: `./App.html` in a
 * `templateUrl` or `./Vars` in a Sass `@use`, for `app.html` and `_vars.scss`.
 *
 * All that is made of a file, and the modules of Vite, have the name in the code. But a watcher
 * tells of the name on the disk. So it is made to tell of the one in the code as well, whatever the
 * file is called by then: it can be renamed, or created later.
 */
export class FileNames {
  /** The names in the code, by their key. */
  readonly #names = new Map<string, Set<string>>()
  /** For each directory, its name on the disk and those in it, by their keys. */
  readonly #directories = new Map<string, { path: string; names: Map<string, string> }>()
  #ignoresCase: boolean | undefined
  #watcher: Watcher | undefined
  #root = ''
  #isRepeating = false

  /** `ignoresCase` is only called when it matters. */
  constructor(private readonly ignoresCase: () => boolean) {}

  /** Has `watcher` tell of files by their names in the code. Its `root` has the name it uses. */
  follow(watcher: Watcher, root: string): void {
    if (watcher === this.#watcher) return
    this.#watcher = watcher
    this.#root = normalizePath(root)
    for (const event of ['change', 'add', 'unlink']) {
      watcher.on(event, (file) => {
        if (this.#isRepeating) return
        this.#isRepeating = true
        try {
          for (const name of this.othersOf(file)) watcher.emit?.(event, name)
        } finally {
          this.#isRepeating = false
        }
      })
    }
  }

  /**
   * To be called for each `file` that something is compiled from, whether it exists or not. Returns
   * the name for a watcher, which is that on the disk: macOS tells of no other one, and neither does
   * Rolldown on Windows.
   */
  add(file: string): string {
    this.#ignoresCase ??= this.ignoresCase()
    if (!this.#ignoresCase || SCRIPT_REGEX.test(file)) return file
    const path = normalizePath(file)
    const key = keyOf(path)
    const names = this.#names.get(key)
    if (names) names.add(path)
    else this.#names.set(key, new Set([path]))
    const onDisk = this.#onDisk(path)
    return onDisk === path ? file : normalize(onDisk)
  }

  /** The other names (normalized) that code has for `file`. */
  othersOf(file: string): string[] {
    if (this.#names.size === 0) return []
    const path = normalizePath(file)
    return [...(this.#names.get(keyOf(path)) ?? [])].filter((name) => name !== path)
  }

  /** To be called when a file was created or deleted, or renamed, which is both. */
  forgetDirectories(): void {
    this.#directories.clear()
  }

  /** The name of a link, not of what it leads to. A file that does not exist has the one it is given. */
  #onDisk(path: string): string {
    const end = path.lastIndexOf('/')
    const name = path.slice(end + 1)
    const directory = this.#read(path.slice(0, end))
    return `${directory.path}/${directory.names.get(keyOf(name)) ?? name}`
  }

  #read(directory: string) {
    let known = this.#directories.get(directory)
    if (!known) {
      const isRoot = keyOf(directory) === keyOf(this.#root)
      // `C:`, or nothing for `/`.
      const isTop = !directory.includes('/')
      const path = isRoot ? this.#root : isTop ? directory : this.#onDisk(directory)
      let names: string[] = []
      try {
        names = readdirSync(`${path}/`)
      } catch {
        // It does not exist, or may not be read.
      }
      known = { path, names: new Map(names.map((name) => [keyOf(name), name])) }
      this.#directories.set(directory, known)
    }
    return known
  }
}
