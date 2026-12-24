import {
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import type { AbsoluteFsPath, MockFileSystem } from './upstream.ts'

/** A package every spec gets. */
interface StandardPackage {
  /** The installed package. */
  dir: string
  /** The files of it the mock file systems hold: its typings. */
  typings: Map<string, string>
}

function readTree(root: string, dir = '', files = new Map<string, string>()): Map<string, string> {
  for (const entry of readdirSync(join(root, dir), { withFileTypes: true })) {
    const file = join(dir, entry.name)
    if (entry.isDirectory()) readTree(root, file, files)
    else files.set(file, readFileSync(join(root, file), 'utf8'))
  }
  return files
}

let standardPackages: Map<string, StandardPackage> | undefined

/** Reads the list `prepare.ts` writes: package name -> [installed package, its typings]. */
function getStandardPackages(): Map<string, StandardPackage> {
  return (standardPackages ??= new Map(
    Object.entries(
      JSON.parse(readFileSync(process.env.OXC_SPECS_PACKAGES!, 'utf8')) as Record<
        string,
        [dir: string, typings: string]
      >,
    ).map(([name, [dir, typings]]) => [name, { dir, typings: readTree(typings) }]),
  ))
}

let tempRoot: string | undefined
let copies = 0

/** A copy of a mock file system on disk, where Oxc reads other files and resolves modules. */
export class DiskCopy {
  readonly root: string

  constructor(private readonly fs: MockFileSystem) {
    if (tempRoot === undefined) {
      const dir = (tempRoot = mkdtempSync(join(tmpdir(), 'oxc-ngtsc-specs-')))
      process.on('exit', () => rmSync(dir, { recursive: true, force: true }))
    }
    // Oxc remembers other files by path, so every compilation gets a new directory.
    this.root = join(tempRoot, String(copies++))
    this.copy(fs.resolve('/'), this.root)
  }

  toDisk(path: string): string {
    return join(this.root, path)
  }

  fromDisk(path: string): string {
    return path.startsWith(`${this.root}/`) ? path.slice(this.root.length) : path
  }

  remove(): void {
    rmSync(this.root, { recursive: true, force: true })
  }

  private copy(from: AbsoluteFsPath, to: string): void {
    mkdirSync(to, { recursive: true })
    for (const name of this.fs.readdir(from)) {
      const path = this.fs.join(from, name)
      const target = join(to, name)
      const stats = this.fs.lstat(path)
      if (stats.isSymbolicLink()) {
        symlinkSync(this.toDisk(this.fs.realpath(path)), target)
      } else if (!stats.isDirectory()) {
        writeFileSync(target, this.fs.readFile(path))
      } else if (path === '/node_modules/typescript') {
        // Only for TypeScript's `lib.*.d.ts`, which the mock file system serves.
      } else if (!this.link(path, target)) {
        this.copy(path, target)
      }
    }
  }

  /** Links a package that every spec gets, unless this one changed it. */
  private link(path: AbsoluteFsPath, target: string): boolean {
    const name = /^\/node_modules\/((?:@angular\/)?[^/]+)$/.exec(path)?.[1]
    const standard = name === undefined ? undefined : getStandardPackages().get(name)
    if (standard === undefined || !this.isUnchanged(path, standard.typings)) return false
    symlinkSync(standard.dir, target)
    return true
  }

  private isUnchanged(root: AbsoluteFsPath, typings: Map<string, string>): boolean {
    let files = 0
    const visit = (dir: AbsoluteFsPath, prefix: string): boolean =>
      this.fs.readdir(dir).every((name) => {
        const path = this.fs.join(dir, name)
        const file = prefix + name
        if (this.fs.lstat(path).isDirectory()) return visit(path, `${file}/`)
        files++
        // Not `readFile`, which the compliance suite patches. All mock file systems share these
        // strings, so after the first comparison this only compares references.
        const { entity } = this.fs['findFromPath'](path)
        if (typeof entity !== 'string' || typings.get(file) !== entity) return false
        typings.set(file, entity)
        return true
      })
    return visit(root, '') && files === typings.size
  }
}
