import type { AngularVersion } from '#binding'

import type { AngularCompilerOptions } from './tsconfig.js'

/** What ngtsc reports for the options themselves, before it compiles a file. */
export interface OptionError {
  /** `NG4003`; ngtsc throws the errors without one. */
  code?: string
  message: string
}

const CATEGORIES = ['warning', 'error', 'suppress']

/** The names `extendedDiagnostics.checks` can have, with the Angular that added each after 19.0. */
const CHECKS: Record<string, [major: number, minor: number] | undefined> = {
  controlFlowPreventingContentProjection: undefined,
  unusedStandaloneImports: undefined,
  invalidBananaInBox: undefined,
  numericCssPropertyRequiresUnit: [22, 3],
  missingControlFlowDirective: undefined,
  textAttributeNotBinding: undefined,
  missingNgForOfLet: undefined,
  missingStructuralDirective: [20, 0],
  suffixNotSupported: undefined,
  interpolatedSignalNotInvoked: undefined,
  uninvokedFunctionInEventBinding: undefined,
  unusedLetDeclaration: undefined,
  skipHydrationNotStatic: undefined,
  unparenthesizedNullishCoalescing: [20, 0],
  deferTriggerMisconfiguration: [21, 0],
  uninvokedTrackFunction: [20, 0],
  nullishCoalescingNotNullable: undefined,
  optionalChainNotNullable: undefined,
  uninvokedFunctionInTextInterpolation: [20, 2],
}
/** The last Angular whose checks are all in `CHECKS`. */
const CHECKS_KNOWN_UNTIL = [22, 3] as const

function isBefore(
  version: AngularVersion | undefined,
  [major, minor]: readonly [number, number],
): boolean {
  return (
    version !== undefined &&
    (version.major < major || (version.major === major && version.minor < minor))
  )
}

/**
 * The options that `angular()` has too and that change what a class is compiled to, with what the
 * plugin takes for one that is not set.
 */
const OUTPUT_OPTIONS = {
  preserveWhitespaces: false,
  // ngtsc has `true`, but the tsconfig of `ng new` says `false`.
  enableI18nLegacyMessageIdFormat: false,
  i18nPreserveWhitespaceForLegacyExtraction: true,
  i18nNormalizeLineEndingsInICUs: false,
  onlyExplicitDeferDependencyImports: false,
  forbidOrphanComponents: false,
  strictInjectionParameters: false,
  strictStandalone: false,
  compileNonExportedClasses: true,
  enableTemplateSourceLocations: false,
  // The compiler decides, by the version of Angular.
  legacyOptionalChaining: undefined,
} satisfies Record<string, boolean | undefined>
type OutputOption = keyof typeof OUTPUT_OPTIONS
export type OutputOptions = { [option in OutputOption]?: boolean }

const OPTION_NAMES = Object.keys(OUTPUT_OPTIONS) as OutputOption[]

/** The Angular that added an option after 19.0. An older one ignores it in the tsconfig. */
const OPTION_SINCE: { [option in OutputOption]?: [major: number, minor: number] } = {
  enableTemplateSourceLocations: [22, 1],
  legacyOptionalChaining: [22, 0],
}

/** Those of the output that the `angularCompilerOptions` set for ngtsc of the Angular `version`. */
export function tsconfigOutputOptions(
  options: AngularCompilerOptions,
  version: AngularVersion | undefined,
): OutputOptions {
  const found: OutputOptions = {}
  for (const name of OPTION_NAMES) {
    const value = options[name]
    if (typeof value === 'boolean' && !isBefore(version, OPTION_SINCE[name] ?? [0, 0])) {
      found[name] = value
    }
  }
  return found
}

/** What to compile with: the options of `angular()`, else those of the tsconfig, else the defaults. */
export function outputOptions(own: OutputOptions, fromTsconfig: OutputOptions = {}): OutputOptions {
  const used: OutputOptions = {}
  for (const name of OPTION_NAMES) {
    used[name] = own[name] ?? fromTsconfig[name] ?? OUTPUT_OPTIONS[name]
  }
  return used
}

/**
 * The errors ngtsc reports for `options` (`verifyCompatibleTypeCheckOptions` and
 * `makeCompilation` in `compiler-cli/src/ngtsc/core/src/compiler.ts`). `version` is the Angular
 * version of the project, the latest without one.
 */
export function angularOptionErrors(
  options: AngularCompilerOptions,
  version?: AngularVersion,
): OptionError[] {
  const errors: OptionError[] = []
  // 22.0.0-next.7 removed `fullTemplateTypeCheck`.
  if (
    isBefore(version, [22, 0]) &&
    options.fullTemplateTypeCheck === false &&
    options.strictTemplates === true
  ) {
    errors.push({
      code: 'NG4002',
      message: `Angular compiler option "strictTemplates" is enabled, however "fullTemplateTypeCheck" is disabled.

Having the "strictTemplates" flag enabled implies that "fullTemplateTypeCheck" is also enabled, so
the latter can not be explicitly disabled.

One of the following actions is required:
1. Remove the "fullTemplateTypeCheck" option.
2. Remove "strictTemplates" or set it to 'false'.

More information about the template type checking compiler options can be found in the documentation:
https://angular.dev/tools/cli/template-typecheck`,
    })
  }

  if (options.extendedDiagnostics && options.strictTemplates === false) {
    errors.push({
      code: 'NG4003',
      message: `Angular compiler option "extendedDiagnostics" is configured, however "strictTemplates" is disabled.

Using "extendedDiagnostics" requires that "strictTemplates" is also enabled.

One of the following actions is required:
1. Remove "strictTemplates: false" to enable it.
2. Remove "extendedDiagnostics" configuration to disable them.`,
    })
  }
  const { defaultCategory, checks } = (options.extendedDiagnostics ?? {}) as {
    defaultCategory?: string
    checks?: Record<string, string>
  }
  if (defaultCategory && !CATEGORIES.includes(defaultCategory)) {
    errors.push({
      code: 'NG4004',
      message: `Angular compiler option "extendedDiagnostics.defaultCategory" has an unknown diagnostic category: "${defaultCategory}".

Allowed diagnostic categories are:
${CATEGORIES.join('\n')}`,
    })
  }
  const names = Object.keys(CHECKS).filter((name) => !isBefore(version, CHECKS[name] ?? [0, 0]))
  // A later Angular may have checks this list does not.
  const areNamesKnown =
    version === undefined ||
    !isBefore({ major: CHECKS_KNOWN_UNTIL[0], minor: CHECKS_KNOWN_UNTIL[1], patch: 0 }, [
      version.major,
      version.minor,
    ])
  for (const [name, category] of Object.entries(checks ?? {})) {
    if (areNamesKnown && !names.includes(name)) {
      errors.push({
        code: 'NG4005',
        message: `Angular compiler option "extendedDiagnostics.checks" has an unknown check: "${name}".

Allowed check names are:
${names.join('\n')}`,
      })
    }
    if (!CATEGORIES.includes(category)) {
      errors.push({
        code: 'NG4004',
        message: `Angular compiler option "extendedDiagnostics.checks['${name}']" has an unknown diagnostic category: "${category}".

Allowed diagnostic categories are:
${CATEGORIES.join('\n')}`,
      })
    }
  }

  const isPartial = options.compilationMode === 'partial'
  // ngtsc throws the first of these.
  const message =
    options.supportTestBed === false && isPartial
      ? 'TestBed support ("supportTestBed" option) cannot be disabled in partial compilation mode.'
      : options.supportJitMode === false && isPartial
        ? 'JIT mode support ("supportJitMode" option) cannot be disabled in partial compilation mode.'
        : options.supportJitMode === false && options.forbidOrphanComponents
          ? 'JIT mode support ("supportJitMode" option) cannot be disabled when forbidOrphanComponents is set to true'
          : undefined
  if (message !== undefined) errors.push({ message })
  return errors
}

/**
 * What to tell the author of a library whose `options` have `generateDeepReexports`. ngtsc then
 * writes `export { Cmp as ɵngExportɵModɵCmp } from './cmp'` into the file of an NgModule for each
 * component, directive and pipe that it exports, unless the library has one entry
 * (`flatModuleOutFile`): an app that imports the NgModule from its own file finds them there.
 */
export function deepReexportsWarning(options: AngularCompilerOptions): string | undefined {
  if (options.generateDeepReexports !== true || options.flatModuleOutFile) return undefined
  return (
    '`generateDeepReexports` is not supported: the file of an NgModule does not get the exports ' +
    'of the components, directives and pipes that the NgModule exports. It makes no difference ' +
    'where apps import from the entry of the library. An app that imports an NgModule from its ' +
    'own file needs them: export the classes in that file.'
  )
}
