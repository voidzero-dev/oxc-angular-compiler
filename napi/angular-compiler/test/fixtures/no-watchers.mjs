/** To be imported before a program. Then it can watch nothing, as if others watched too much. */
import fs from 'node:fs'
import { syncBuiltinESMExports } from 'node:module'

fs.watch = (path) => {
  const text = `System limit for number of file watchers reached, watch '${String(path)}'`
  throw Object.assign(new Error(`ENOSPC: ${text}`), { code: 'ENOSPC', syscall: 'watch', path })
}
syncBuiltinESMExports()
