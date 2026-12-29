/**
 * Stands in for the script that type checks. The file `check.json` beside the tsconfig says how a
 * check ends: with `crash`, or with a result that has what is in there. While it has `wait`, a check
 * goes on. Each one adds a line to `checks.txt`.
 */
import { appendFileSync, readFileSync, writeSync } from 'node:fs'
import { dirname, join } from 'node:path'

let directory = ''
let changes = []

function read() {
  try {
    return JSON.parse(readFileSync(join(directory, 'check.json'), 'utf8'))
  } catch {
    // It is just being written.
    return { wait: true }
  }
}

process.on('disconnect', () => process.exit())
process.on('message', async ({ id, type, options, changes: next }) => {
  if (type === 'close') process.exit()
  if (type === 'open') directory = dirname(options.tsconfig)
  if (type === 'update') changes.push(next)
  if (type !== 'check') return process.send({ id })
  appendFileSync(join(directory, 'checks.txt'), `${JSON.stringify({ options, changes })}\n`)
  changes = []
  let state = read()
  while (state.wait) {
    await new Promise((resolve) => setTimeout(resolve, 10))
    state = read()
  }
  if (state.crash) {
    writeSync(2, 'thread panicked at the disco\n')
    process.exit(134)
  }
  const files = (state.files ?? ['src/app.ts']).map((file) =>
    join(directory, file).replaceAll('\\', '/'),
  )
  const result = { diagnostics: [], text: '', errorCount: 0, warningCount: 0, ...state, files }
  process.send({ id, result, memory: 2 ** 28 })
})
