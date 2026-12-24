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

/** Runs something after a test. Tests that run at the same time have to pass their own. */
type OnTestFinished = (clean: () => void) => void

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

export function createProject(
  files: Record<string, string> = {},
  after: OnTestFinished = onTestFinished,
): TypeCheckProject {
  const directory = realpathSync.native(mkdtempSync(join(tmpdir(), 'type-check-')))
  after(() => rmSync(directory, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }))
  cpSync(join(import.meta.dirname, 'fixtures/type-check'), directory, { recursive: true })
  symlinkSync(join(packageDirectory, 'node_modules'), join(directory, 'node_modules'), 'junction')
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
