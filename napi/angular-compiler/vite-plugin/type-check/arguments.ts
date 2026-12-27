/** What the arguments of `ngc` ask for, besides what the options of TypeScript say. */
export interface NgcArguments {
  action: 'check' | 'watch' | 'help' | 'version' | 'error'
  /** What is wrong with the arguments, for `error`. */
  message?: string
}

/** The values that `ngc` accepts for this option. A type check has no use for it. */
const MISSING_TRANSLATION = ['error', 'warning', 'ignore']

/**
 * The part of `readNgcCommandLineAndConfiguration` that upstream does with yargs.
 *
 * TypeScript has `-h` and `-v` as well. `ngc` does not show anything for these.
 */
export function parseNgcArguments(args: string[]): NgcArguments {
  // What follows `--` is not an option.
  const end = args.indexOf('--')
  const options = end < 0 ? args : args.slice(0, end)
  if (flag(options, 'help', 'h')) return { action: 'help' }
  if (flag(options, 'version', 'v')) return { action: 'version' }
  for (const [index, option] of options.entries()) {
    const given = /^--missingTranslation(?:=(.*))?$/s.exec(option)
    if (!given) continue
    // Another option is not its value.
    const next = options[index + 1] ?? ''
    const value = given[1] ?? (next.startsWith('-') ? '' : next)
    if (!MISSING_TRANSLATION.includes(value)) {
      const choices = MISSING_TRANSLATION.map((choice) => `"${choice}"`).join(', ')
      return {
        action: 'error',
        message: `Invalid values:\n  Argument: missingTranslation, Given: "${value}", Choices: ${choices}`,
      }
    }
  }
  return { action: flag(options, 'watch', 'w') ? 'watch' : 'check' }
}

/** Whether a flag is set: `--name`, `-n`, `--name=true`, `--name true`. The last one counts. */
function flag(args: string[], name: string, alias: string): boolean {
  let isSet = false
  for (const [index, arg] of args.entries()) {
    if (arg === `--${name}` || arg === `-${alias}`) isSet = args[index + 1] !== 'false'
    else if (arg === `--no-${name}`) isSet = false
    else if (arg.startsWith(`--${name}=`)) isSet = arg.slice(name.length + 3) === 'true'
  }
  return isSet
}
