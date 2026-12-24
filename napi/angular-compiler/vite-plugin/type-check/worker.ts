/**
 * The process that type checks a project: `../utils/type-check-process.ts` forks this script and
 * talks to it with the messages of `./protocol.ts`. An error in the type checker only ends this
 * process.
 */
import { TypeChecker } from '#binding'

import { withInstalledAngularVersion } from './options.ts'
import type { TypeCheckRequest, TypeCheckResponse } from './protocol.js'

let checker: TypeChecker | undefined

process.on('message', async (request: TypeCheckRequest) => {
  if (request.type === 'close') return end()
  const { id } = request
  try {
    const result = await handle(request)
    respond({ id, result, memory: result && process.memoryUsage.rss() })
  } catch (error) {
    respond({ id, error: error instanceof Error ? error.message : String(error) })
  }
})

// Also when the other process was killed.
process.on('disconnect', end)

async function handle(request: Exclude<TypeCheckRequest, { type: 'close' }>) {
  if (request.type === 'open') {
    if (checker) throw new Error('This process already type checks a project.')
    checker = new TypeChecker(withInstalledAngularVersion(request.options))
    return undefined
  }
  if (!checker) throw new Error('No project was opened.')
  if (request.type === 'check') return checker.check(request.output)
  checker.update(request.changes)
  return undefined
}

function respond(response: TypeCheckResponse) {
  // The other process may be gone by now.
  if (process.connected) process.send!(response, undefined, undefined, () => {})
}

/** Ends this process at once. `process.exit()` would wait for a check that is running. */
function end() {
  process.kill(process.pid, 'SIGKILL')
}
