import { posix } from 'node:path'

import { normalizePath } from 'vite'

import { realPathOrSelf } from './dts.js'

/**
 * The two names of a file if a directory above it, such as Vite's root, is not spelled like its real
 * path: it can be a link, or be in another case than on the disk. All paths are normalized.
 *
 * Vite names most modules by its root, and its watcher all files below that. The compiler names a
 * file by its real path if it does not find it by an import of the compiled file.
 *
 * This is for scripts. `FileNames` is for templates and styles, whatever part of a path differs.
 */
export class RootNames {
  /** The directory and those above it, by its name and by their real path. The deepest is first. */
  readonly #directories: [name: string, real: string][]

  private constructor(directories: [name: string, real: string][]) {
    this.#directories = directories
  }

  /** Nothing if `root`, a directory, is a real path. */
  static of(root: string, realPath = realPathOrSelf): RootNames | undefined {
    const directory = (path: string) => normalizePath(path).replace(/\/?$/, '/')
    const directories: [name: string, real: string][] = []
    let name = directory(root)
    let real = directory(realPath(name))
    while (name !== real) {
      directories.push([name, real])
      name = posix.join(name, '../')
      real = posix.join(real, '../')
      // Files next to the root have two names, too, but not those next to a link.
      if (directory(realPath(name)) !== real) break
    }
    return directories.length > 0 ? new RootNames(directories) : undefined
  }

  /** `file` by the root. */
  byRoot(file: string): string {
    for (const [name, real] of this.#directories) {
      if (file.startsWith(name)) return file
      if (file.startsWith(real)) return name + file.slice(real.length)
    }
    return file
  }

  /** The other name of `file`, if it has two. */
  other(file: string): string | undefined {
    for (const [name, real] of this.#directories) {
      if (file.startsWith(name)) return real + file.slice(name.length)
      if (file.startsWith(real)) return name + file.slice(real.length)
    }
    return undefined
  }
}
