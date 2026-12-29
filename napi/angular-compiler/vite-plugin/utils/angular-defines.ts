import type { UserConfig } from 'vite'

/** What tells Angular how it is built. The app's code and its libraries ask for these names. */
const NAMES = ['ngDevMode', 'ngJitMode', 'ngI18nClosureMode']

type Defines = Record<string, unknown> | undefined

/**
 * Those of `NAMES` that the config of the user defines, as the text of an expression. The hook
 * `config` returns them for its own values: Vite merges what a plugin returns over the config, and
 * an app that compiles templates at run time needs `define: { ngJitMode: 'true' }`.
 *
 * `first` is what the config has at the place that they are for, which counts more.
 */
export function definedByUser(config: UserConfig, first?: Defines): Record<string, string> {
  const oxc = config.oxc ? (config.oxc.define as Defines) : undefined
  const all: Defines = { ...oxc, ...config.define, ...first }
  return Object.fromEntries(
    NAMES.filter((name) => all[name] !== undefined).map((name) => {
      const value = all[name]
      // As Vite reads its `define`.
      return [name, typeof value === 'string' ? value : JSON.stringify(value)]
    }),
  )
}
