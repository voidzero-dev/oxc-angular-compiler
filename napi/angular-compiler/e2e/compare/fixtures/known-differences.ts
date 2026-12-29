/**
 * Fixtures whose output differs from Angular's in documented ways, keyed by
 * `category/name`. Each entry lists every difference and why it exists.
 *
 * A listed fixture is reported as a known difference only while it differs in exactly what the
 * entry (and `GLOBAL_KNOWN_DIFFERENCES`) lists: a difference anywhere else (another static field,
 * class, top-level function or constant, export, import, metadata call or top-level statement)
 * still fails, and so does a listed difference that no longer occurs, so fixed entries get
 * removed.
 */
import type { ImportDiff } from '../src/compare.js'

export interface KnownDifference {
  /** `Class.field` of every static field that differs, e.g. `MyComponent.ɵcmp`. */
  fields: string[]
  /** Every class whose declaration (apart from its `static ɵxxx` fields) differs. */
  classes?: string[]
  /** Every top-level function or constant that differs, is missing or is extra. */
  functions?: string[]
  /** Every export that is missing, extra or points at another binding. */
  exports?: string[]
  /** Every import difference, exactly as `compareImports` reports it. */
  importDiffs?: ImportDiff[]
  /** Every setClassMetadata difference, as `Class.field`, e.g. `MyComponent.setClassMetadata`. */
  metadataDiffs?: string[]
  /**
   * Every other top-level statement that differs, by `StatementDiff.label`, e.g.
   * `ɵɵsetNgModuleScope(AppModule)`.
   */
  statements?: string[]
  /** Why each difference exists. */
  reasons: string[]
}

const DOM_ONLY =
  'templates use ɵɵelementStart/ɵɵlistener where a full ngtsc build of a standalone component without directive dependencies emits the DOM-only ɵɵdomElementStart/ɵɵdomListener'
const COMPONENT_DEPS =
  'dependencies use the local-compilation ɵɵgetComponentDepsFactory(Cmp, imports) where a full ngtsc build lists the resolved dependencies'
const ALIASED_INJECTABLE =
  'an aliased @Injectable compiles to a broken ɵprov under ngtsc — its needsFactory check compares the written decorator name, so the factory (and setClassMetadata) are never emitted; Oxc emits a working ɵfac (issue #507, kept deliberately)'
const INJECTABLE_WITH_PARAMETER_DECORATOR =
  'an @Injectable class that also has @Inject() or @Optional() compiles to a broken ɵprov under ngtsc — its needsFactory check leaves the factory (and setClassMetadata) to any other decorator of @angular/core, and these write none, so the class cannot be injected; Oxc emits a working ɵfac (kept deliberately, like an aliased @Injectable)'

const NG_MODULE_SCOPE =
  'ɵɵsetNgModuleScope runs unguarded where Angular wraps it in `ngJitMode`: Oxc compiles one file at a time and resolves component dependencies at runtime through the scope it registers, so production builds (ngJitMode = false) still need it'

const INJECTOR_EXPORTS =
  'ɵinj leaves out an `exports` entry that `declarations` also lists, as a full ngtsc build does (a declaration is a component, directive or pipe, which gives no providers); ngtsc local mode keeps it'

const NEWLINE_COMBINATOR =
  'a line break in a selector separates two compounds, which are both scoped, where ngtsc scopes only the last one: it splits on spaces only. The Angular CLI prints the selector with a space before ngtsc reads it, so apps built with it have the same styles as with Oxc (issue #175, kept deliberately)'

const ESCAPED_ICU_MARKUP =
  "the markup in an ICU is the text of the template, where ngtsc takes it from the file: in a string literal with escapes it keeps their backslashes, and the element's title is \\'yes\\' instead of yes (upstream bug)"

const MULTIPLICATION_GROUPING =
  'the parentheses of `a * (b * c)` stay, where ngtsc loses them: the printer of TypeScript takes `*` for associative and writes `a * b * c`, which has other last digits (0.7 * (0.1 * 3) is 0.21000000000000002, 0.7 * 0.1 * 3 is 0.20999999999999996). It does the same with `&`, `|` and `^`, where the result is equal'

/**
 * Differences every fixture may have, matched against the labels `KnownDifference` uses. A
 * fixture whose differences are all documented here or in its own entry is reported as a known
 * difference with these reasons. They never go stale.
 */
export const GLOBAL_KNOWN_DIFFERENCES: Array<{ label: RegExp; reason: string }> = []

export const KNOWN_DIFFERENCES: Record<string, KnownDifference> = {
  'class-metadata/class-metadata-ngmodule': {
    fields: [],
    statements: ['ɵɵsetNgModuleScope(TestableModule)'],
    reasons: [NG_MODULE_SCOPE],
  },
  'providers/full-mode-declarations': {
    fields: [],
    statements: ['ɵɵsetNgModuleScope(HighlightModule)'],
    reasons: [NG_MODULE_SCOPE],
  },
  'injector/injector-with-both': {
    fields: [],
    statements: ['ɵɵsetNgModuleScope(FullModule)'],
    reasons: [NG_MODULE_SCOPE],
  },
  'injector/injector-with-imports': {
    fields: [],
    statements: ['ɵɵsetNgModuleScope(FeatureModule)'],
    reasons: [NG_MODULE_SCOPE],
  },
  'injector/injector-with-spread-declarations': {
    fields: [],
    statements: ['ɵɵsetNgModuleScope(SpreadModule)'],
    reasons: [NG_MODULE_SCOPE],
  },
  'injector/injector-with-exports': {
    fields: ['ExportingModule.ɵinj'],
    statements: ['ɵɵsetNgModuleScope(ExportingModule)'],
    reasons: [NG_MODULE_SCOPE, INJECTOR_EXPORTS],
  },
  'animations/animation-metadata-with-change-detection': {
    fields: ['AnimationsWithOnPushComponent.ɵcmp'],
    reasons: [DOM_ONLY, COMPONENT_DEPS],
  },
  'edge-cases/aliased-injectable': {
    fields: ['AliasedService.ɵfac'],
    metadataDiffs: ['AliasedService.setClassMetadata'],
    reasons: [ALIASED_INJECTABLE],
  },
  'edge-cases/injectable-with-parameter-decorator': {
    fields: ['ConfigService.ɵfac'],
    metadataDiffs: ['ConfigService.setClassMetadata'],
    reasons: [INJECTABLE_WITH_PARAMETER_DECORATOR],
  },
  'edge-cases/forwardref-basic-import': {
    fields: ['ForwardRefBasicImportComponent.ɵcmp'],
    reasons: [COMPONENT_DEPS],
  },
  'edge-cases/forwardref-mixed-imports': {
    fields: ['ForwardRefMixedImportsComponent.ɵcmp'],
    reasons: [COMPONENT_DEPS],
  },
  'edge-cases/forwardref-multiple-imports': {
    fields: ['ForwardRefMultipleImportsComponent.ɵcmp'],
    reasons: [COMPONENT_DEPS],
  },
  'edge-cases/forwardref-with-template': {
    fields: ['ForwardRefWithTemplateComponent.ɵcmp'],
    reasons: [COMPONENT_DEPS],
  },
  'host-directives/host-directives-with-change-detection': {
    fields: ['HostDirectivesOnPushComponent.ɵcmp'],
    reasons: [DOM_ONLY, COMPONENT_DEPS],
  },
  'i18n/i18n-icu-markup-in-escaped-literal': {
    fields: ['I18nIcuEscapedMarkupComponent.ɵcmp'],
    reasons: [ESCAPED_ICU_MARKUP],
  },
  'regressions/formfield-alias-repro': {
    fields: ['AppComponent.ɵcmp'],
    reasons: [COMPONENT_DEPS],
  },
  'regressions/multiplication-grouping': {
    fields: ['MultiplicationGroupingComponent.ɵcmp'],
    reasons: [MULTIPLICATION_GROUPING],
  },
  'styles/shadow-css-newline-combinator': {
    fields: ['NewlineCombinatorComponent.ɵcmp'],
    reasons: [NEWLINE_COMBINATOR],
  },
}
