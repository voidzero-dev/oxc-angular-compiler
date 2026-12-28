import type { TestProject } from 'vitest/node'

// Longer than any test takes on a busy machine.
const LIMIT = 5 * 60_000

/**
 * Ends a run of CI in which no test has ended for `LIMIT`, and names the tests that it waited for.
 *
 * Vitest's own time limits are timers in the process of the test file. They do not fire when its
 * main thread is blocked, as by https://github.com/notify-rs/notify/issues/1051, and loading a
 * file has none. This is a timer in Vitest's main process, so the test files run as without it.
 */
export default function watchdog({ vitest }: TestProject) {
  if (!process.env.CI) return
  let ended = 0
  let since = Date.now()
  const timer = setInterval(() => {
    let count = 0
    const waiting: string[] = []
    for (const file of vitest.state.getTestModules()) {
      const tests = [...file.children.allTests()]
      const isPending = tests.map((test) => test.result().state === 'pending')
      count += isPending.filter((pending) => !pending).length
      if (tests.length === 0) waiting.push(`${file.relativeModuleId} (not loaded)`)
      // The tests of a file run one after the other. The result of the last one that ended may be
      // missing here, as Vitest sends the results some time later.
      const next = tests[isPending.indexOf(true)]
      if (next) waiting.push(`${file.relativeModuleId} > ${next.fullName}`)
    }
    if (count !== ended) {
      ended = count
      since = Date.now()
    }
    if (Date.now() - since < LIMIT) return

    clearInterval(timer)
    process.exitCode = 1
    console.error(
      `No test has ended for ${LIMIT / 60_000} minutes, so the run ends here. It waited for:\n` +
        waiting.map((name) => `  ${name}\n`).join('') +
        'or for the test after it. No time limit of Vitest has ended that, so the main thread of ' +
        'the process is probably blocked.',
    )
    // Like Ctrl+C pressed twice: the first call waits for the tests, the second kills them.
    void vitest.cancelCurrentRun('keyboard-input')
    void vitest.cancelCurrentRun('keyboard-input')
  }, 10_000)
  return () => clearInterval(timer)
}
