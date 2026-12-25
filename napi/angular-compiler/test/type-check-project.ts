import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { onTestFinished } from 'vitest'

const packageDirectory = join(import.meta.dirname, '..')

/** A copy of `fixtures/type-check` for one test, without errors. */
export interface TypeCheckProject {
  /** Its directory, as the type checker writes paths. */
  root: string
  tsconfig: string
  /** The path of a file, as the type checker writes it. */
  path: (file: string) => string
  write: (file: string, text: string) => void
  /** Replaces something in a file, which has to be there. */
  edit: (file: string, from: string, to: string) => void
  remove: (file: string) => void
}

export function createProject(files: Record<string, string> = {}): TypeCheckProject {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), 'type-check-')))
  onTestFinished(() =>
    rmSync(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }),
  )
  cpSync(join(import.meta.dirname, 'fixtures/type-check'), directory, { recursive: true })
  // Not a link to `node_modules`: the links in there are relative, and Windows follows those from
  // the place of the junction that leads to them. `ngc` finds nothing there either.
  const core = 'node_modules/@angular/core'
  mkdirSync(join(directory, dirname(core)), { recursive: true })
  symlinkSync(realpathSync.native(join(packageDirectory, core)), join(directory, core), 'junction')
  const root = directory.replaceAll('\\', '/')
  const project: TypeCheckProject = {
    root,
    tsconfig: `${root}/tsconfig.json`,
    path: (file) => `${root}/${file}`,
    write(file, text) {
      mkdirSync(dirname(join(directory, file)), { recursive: true })
      writeFileSync(join(directory, file), text)
    },
    edit(file, from, to) {
      const text = readFileSync(join(directory, file), 'utf8')
      if (!text.includes(from)) throw new Error(`${file} does not have ${from}`)
      writeFileSync(
        join(directory, file),
        text.replace(from, () => to),
      )
    },
    remove: (file) => rmSync(join(directory, file)),
  }
  for (const [file, text] of Object.entries(files)) project.write(file, text)
  return project
}
