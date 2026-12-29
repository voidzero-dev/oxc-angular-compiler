import { readdirSync } from 'node:fs'
import { normalize } from 'node:path'

import { normalizePath } from 'vite'

import { foldCase } from './case-sensitive.js'

/** Vite has two modules for a script that is imported by two names, and `RootNames` is for those. */
const SCRIPT_REGEX = /\.[cm]?[jt]sx?$/

interface Watcher {
  readonly options?: { useFsEvents?: boolean }
  on(event: string, listener: (file: string) => void): unknown
  emit?(event: string, file: string): unknown
}

/** All that follow a watcher: each project of Vitest has a plugin of its own for the same one. */
const followers = new WeakMap<Watcher, Set<FileNames>>()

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
  /** What `add` returned. */
  readonly #added = new Map<string, string>()
  /** For each directory, its name on the disk and those in it, by themselves and by their keys. */
  readonly #directories = new Map<string, { path: string; names: Map<string, string> }>()
  #ignoresCase: boolean | undefined
  #root = ''
  #isFsEvents = false

  /** `ignoresCase` is only called when it matters. */
  constructor(private readonly ignoresCase: () => boolean) {}

  /** Has `watcher` tell of files by their names in the code. `root` is that of Vite. */
  follow(watcher: Watcher, root: string): void {
    this.#isFsEvents = !!watcher.options?.useFsEvents
    // A watcher keeps the spelling of the root, except for that of macOS.
    this.#root = this.#isFsEvents ? '' : normalizePath(root)
    this.forgetDirectories()
    if (!this.#isCaseIgnored()) return
    const known = followers.get(watcher)
    if (known) return void known.add(this)
    const all = new Set<FileNames>([this])
    followers.set(watcher, all)
    let isRepeating = false
    for (const event of ['change', 'add', 'unlink']) {
      watcher.on(event, (file) => {
        if (isRepeating) return
        isRepeating = true
        try {
          const others = new Set([...all].flatMap((names) => names.othersOf(file)))
          for (const name of others) watcher.emit?.(event, name)
        } finally {
          isRepeating = false
        }
      })
    }
  }

  /**
   * To be called for each `file` that something is compiled from, whether it exists or not: events
   * are repeated for its name. Returns that for a watcher, see `onDisk`. A script is left alone.
   */
  add(file: string): string {
    const known = this.#added.get(file)
    if (known !== undefined) return known
    if (SCRIPT_REGEX.test(file) || !this.#isCaseIgnored()) return file
    const path = normalizePath(file)
    const key = keyOf(path)
    const names = this.#names.get(key)
    if (names) names.add(path)
    else this.#names.set(key, new Set([path]))
    const name = this.onDisk(file)
    this.#added.set(file, name)
    return name
  }

  /**
   * The name that a watcher is to have for `file`, which is that on the disk: macOS tells of no other
   * one, and neither does Rolldown on Windows. A link has its own name, not that of its target.
   */
  onDisk(file: string): string {
    if (!this.#isCaseIgnored()) return file
    const path = normalizePath(file)
    const onDisk = this.#find(path)
    return onDisk === path ? file : normalize(onDisk)
  }

  /** The same for a script that Vite may watch by its name in the code: only macOS needs another. */
  ofScript(file: string): string {
    return this.#isFsEvents ? this.onDisk(file) : file
  }

  /** The other names (normalized) that code has for `file`. */
  othersOf(file: string): string[] {
    if (this.#names.size === 0) return []
    const path = normalizePath(file)
    return [...(this.#names.get(keyOf(path)) ?? [])].filter((name) => name !== path)
  }

  /**
   * To be called for each event, as any can come with a new name: a watcher can tell of a file that is
   * renamed only in its case as of an edit, and tells nothing of a new one next to the root.
   */
  forgetDirectories(): void {
    this.#added.clear()
    this.#directories.clear()
  }

  #isCaseIgnored(): boolean {
    return (this.#ignoresCase ??= this.ignoresCase())
  }

  /** A file that does not exist has the name that it is given. */
  #find(path: string): string {
    const end = path.lastIndexOf('/')
    const name = path.slice(end + 1)
    const directory = this.#read(path.slice(0, end))
    return `${directory.path}/${directory.names.get(name) ?? directory.names.get(keyOf(name)) ?? name}`
  }

  #read(directory: string) {
    let known = this.#directories.get(directory)
    if (!known) {
      const isRoot = keyOf(directory) === keyOf(this.#root)
      // Vite gives the watcher the files next to the root by either name of that: a linked package has
      // its real path.
      const isAboveRoot = keyOf(this.#root).startsWith(keyOf(`${directory}/`))
      // `C:`, or nothing for `/`.
      const isTop = !directory.includes('/')
      const path = isRoot ? this.#root : isAboveRoot || isTop ? directory : this.#find(directory)
      let names: string[] = []
      try {
        names = readdirSync(`${path}/`)
      } catch {
        // It does not exist, or may not be read.
      }
      known = { path, names: new Map(names.map((name) => [keyOf(name), name])) }
      // A disk that tells `a` from `A` has both, if only that of TypeScript ignores case.
      for (const name of names) known.names.set(name, name)
      this.#directories.set(directory, known)
    }
    return known
  }
}
