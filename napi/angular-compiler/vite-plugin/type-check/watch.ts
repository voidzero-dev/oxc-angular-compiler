import { EOL } from 'node:os'

import type { TypeChecker, TypeCheckResult } from '#binding'

import { watchFiles, type Change } from './watch-files.ts'

/** How long `ngc` waits for more changes, so that files that are saved together are checked once. */
const DELAY = 250

/** `ngc` does not check again for these. Of names that start with a dot, it means to say so too. */
const IGNORED = /^\.|\.js$|\.map$|\.metadata\.json|^node_modules$/

/**
 * `performWatchCompilation` of `compiler-cli/src/perform_watch.ts` and `watchMode` of `main.ts`:
 * checks the project again whenever something in the directory of its tsconfig changes. Prints
 * what `ngc` prints. The exit code is that of the first check, and the process goes on as long as
 * it watches files.
 */
export async function watchProject(checker: TypeChecker, directory: string): Promise<number> {
  let changes = new Map<string, Change>()
  let isIncomplete = false
  let timer: NodeJS.Timeout | undefined
  let isChecking = true
  // Before the first check, so that nothing is missed that changes while it runs.
  const watcher = watchFiles(
    directory,
    (name) => IGNORED.test(name),
    (path, change) => {
      const before = changes.get(path)
      if (before === 'added' && change === 'removed') changes.delete(path)
      else if (before === 'removed' && change === 'added') changes.set(path, 'changed')
      else if (before !== 'added') changes.set(path, change)
      schedule()
    },
    () => {
      isIncomplete = true
      schedule()
    },
  )

  const first = await check()
  if (!first.isConfigured) {
    // `ngc` reads the configuration before it begins to watch, and gives up here.
    watcher.close()
    return first.exitCode
  }
  // The caller of `ngc`'s watch mode prints the first errors again.
  if (first.text) console.error(first.text)
  isChecking = false
  schedule()
  return first.exitCode

  async function check(): Promise<TypeCheckResult> {
    const result = await checker.check({ diagnostics: false, text: 'color' })
    if (result.text) console.error(result.text)
    if (result.isConfigured) {
      const outcome = result.exitCode === 0 ? 'complete' : 'failed'
      say(`Compilation ${outcome}. Watching for file changes.`)
    }
    return result
  }

  function schedule() {
    clearTimeout(timer)
    if (!isChecking && (changes.size > 0 || isIncomplete)) timer = setTimeout(recheck, DELAY)
  }

  async function recheck() {
    say('File change detected. Starting incremental compilation.')
    const update = { changed: [], added: [], removed: [] } as Record<Change, string[]>
    for (const [path, change] of changes) update[change].push(path)
    checker.update({ ...update, isIncomplete })
    changes = new Map()
    isIncomplete = false
    isChecking = true
    await check()
    isChecking = false
    schedule()
  }
}

/** `createMessageDiagnostic`, printed. */
function say(message: string) {
  console.error(`\x1b[94mmessage\x1b[0m\x1b[90m TS100: \x1b[0m${message}${EOL}`)
}
