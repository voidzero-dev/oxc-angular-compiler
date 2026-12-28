/**
 * `oxc-ngc`: `ngc --noEmit` with this package's type checker.
 *
 * Ports `main` and `readNgcCommandLineAndConfiguration` of `compiler-cli/src/main.ts`. The options
 * of TypeScript are read by the binding.
 */
import { readFileSync } from 'node:fs'
import { dirname } from 'node:path'

import { TypeChecker, typeCheckProject } from '#binding'

import { parseNgcArguments } from './arguments.ts'
import { withInstalledAngularVersion } from './options.ts'
import { watchProject } from './watch.ts'

const HELP = `oxc-ngc [options]

Type checks an Angular project, its templates included, as "ngc --noEmit" does.
It never writes a file, with or without --noEmit.

Options:
  -p, --project <path>  The tsconfig, or its directory [default: the current directory]
  -w, --watch           Check again when a file in the directory of the tsconfig changes
      --checkers <n>    The number of type checkers that work at the same time
      --noEmit          Accepted, as there is nothing else to do
      --help            Show this text
      --version         Show the version

All other options are those of TypeScript, such as "--strict false". They win over the options of
the tsconfig. Options of Angular, such as "strictTemplates", belong in the "angularCompilerOptions"
of the tsconfig.

The exit code is 0 without errors, 1 with errors, and 2 if the compiler itself failed.
`

async function main(args: string[]): Promise<number> {
  const { action, message } = parseNgcArguments(args)
  switch (action) {
    case 'help':
      process.stdout.write(HELP)
      return 0
    case 'version':
      process.stdout.write(`${version()}\n`)
      return 0
    case 'error':
      console.error(`${HELP}\n${message}`)
      return 1
  }
  const checker = new TypeChecker(withInstalledAngularVersion({ args }))
  if (action === 'watch') return watchProject(checker, dirname(typeCheckProject({ args })))
  const { text, exitCode } = await checker.check({
    diagnostics: false,
    text: 'color',
    files: false,
  })
  if (text) console.error(text)
  return exitCode
}

function version(): string {
  const file = new URL('../../package.json', import.meta.url)
  return JSON.parse(readFileSync(file, 'utf8')).version
}

process.title = 'Angular Compiler (oxc-ngc)'
process.exitCode = await main(process.argv.slice(2))
