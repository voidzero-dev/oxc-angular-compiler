import { EOL } from 'node:os'

import type { TypeChecker, TypeCheckResult } from '#binding'

import { watchFiles } from './watch-files.ts'

/** How long `ngc` waits for more changes, so that files that are saved together are checked once. */
const DELAY = 250

/**
 * `ngc` does not check again for these, except for the directories with a dot. There is no source
 * in those, and tools write to them all the time.
 */
const IGNORED = /\.js$|\.map$|\.metadata\.json|^node_modules$|^\.(angular|git|hg|nx|svn)$/

/**
 * `performWatchCompilation` of `compiler-cli/src/perform_watch.ts` and `watchMode` of `main.ts`:
 * checks the project again whenever something in the directory of its tsconfig changes. Prints
 * what `ngc` prints. The exit code is that of the first check, and the process goes on as long as
 * it watches files.
 */
export async function watchProject(checker: TypeChecker, directory: string): Promise<number> {
  let changed = new Set<string>()
  let isIncomplete = false
  let timer: NodeJS.Timeout | undefined
  let isChecking = true
  let isWatching = false
  let problem: Error | undefined
  // Before the first check, so that nothing is missed that changes while it runs.
  const watcher = watchFiles(
    directory,
    (name) => IGNORED.test(name),
    (path) => {
      changed.add(path)
      schedule()
    },
    () => {
      isIncomplete = true
      schedule()
    },
    {
      onError(error) {
        problem = error
        sayProblem()
      },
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
  isWatching = true
  sayProblem()
  isChecking = false
  schedule()
  return first.exitCode

  async function check(): Promise<TypeCheckResult> {
    const result = await checker.check({ diagnostics: false, text: 'color', files: false })
    if (result.text) console.error(result.text)
    if (result.isConfigured) {
      const outcome = result.exitCode === 0 ? 'complete' : 'failed'
      say(`Compilation ${outcome}. Watching for file changes.`)
    }
    return result
  }

  /** `ngc` ends with this error. */
  function sayProblem() {
    if (isWatching && problem) say(`${problem}. Looking for file changes every few seconds.`)
  }

  function schedule() {
    clearTimeout(timer)
    if (!isChecking && (changed.size > 0 || isIncomplete)) timer = setTimeout(recheck, DELAY)
  }

  async function recheck() {
    say('File change detected. Starting incremental compilation.')
    checker.update({ changed: [...changed], isIncomplete })
    changed = new Set()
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
