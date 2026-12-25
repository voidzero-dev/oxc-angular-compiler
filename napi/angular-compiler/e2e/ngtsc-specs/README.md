# ngtsc specs

Runs the test suites of Angular's own compiler (`packages/compiler-cli` in the Angular submodule)
with `oxc_angular_compiler` behind them, so that Angular's tests say where Oxc behaves differently
from ngtsc.

```sh
pnpm build-dev                    # in napi/angular-compiler, builds the binding
cd e2e/ngtsc-specs
pnpm specs                        # every suite, with ngtsc and with Oxc
pnpm specs oxc                    # only with Oxc
pnpm specs oxc --suite 'compliance/full' --filter 'let'
pnpm specs --record && pnpm specs:diff 'should compile Injectables'
```

A run fails when a spec fails that is not a known failure, **and** when a known failure passes or
no longer exists.

## Backends

- `ngtsc` runs the specs as they are. It validates the harness, so it has no known failures.
- `oxc` replaces `ngp_test_driver.ts`, which upstream uses to run the same specs with its native
  preprocessor (`isNgpTestMode()`). `src/oxc_driver.ts` answers the same calls: it copies the
  mock file system to a temporary directory, compiles every source file with
  `transformAngularFileSync`, removes the types with TypeScript, adds the declarations with
  `injectDtsDeclarations` and turns errors into `ts.Diagnostic`s. Diagnostics are gathered in
  ngtsc's order, and TypeScript's own errors come from the untouched sources. A diagnostic has the
  code, position, text and other places that Oxc's error has. The driver only moves the text that
  ngtsc chains to a message (`CHAINED_TEXT`) or has at a class of another file
  (`RELATED_IN_OTHER_FILE`), and gives an error without a code the code 0.

Upstream also relaxes assertions for its preprocessor in a few files. The harness turns that off
(`RELAXES_ASSERTIONS` in `src/prepare.ts`), so Oxc is held to what ngtsc does.

## Suites

| Suite          | Upstream                   | Backends   |
| -------------- | -------------------------- | ---------- |
| `compliance/*` | `test/compliance`          | ngtsc, oxc |
| `ngtsc/*`      | `test/ngtsc`               | ngtsc, oxc |
| `typecheck/*`  | `src/ngtsc/typecheck/test` | ngtsc      |

`compliance/partial` is the harness's own spec for the `GOLDEN_PARTIAL.js` files, which upstream
checks in Bazel. `compliance/linked` runs the golden files through Oxc's linker.

`compliance/full-masked` is `compliance/full` without the differences that
`e2e/compare/fixtures/known-differences.ts` documents and most components and NgModules have
(`dependencies` and the guard of `ɵɵsetNgModuleScope`; see `src/normalizer.ts`). Look there for
other differences of a spec that fails in `compliance/full`.

Upstream repeats the `ngtsc` and `typecheck` specs for four mock file systems. Those cover ngtsc's
path handling, so only the native one runs.

## Formatting

Specs look for text (`toContain('...')`), and Oxc does not print like TypeScript. `src/print.ts`
therefore rebuilds the code Oxc generated as syntax nodes and has TypeScript print them, which is
how ngtsc's output gets its formatting. Code counts as copied, and is kept, where Oxc's source map
leads to the same text in the source file.
Only spacing, quotes, line breaks and redundant parentheses can change that way. Names, order,
comments, imports and structure stay as Oxc emitted them, and user code stays as it is.

The specs with a source map get TypeScript's map of that second print, chained with Oxc's
(`src/compose_source_maps.ts`). In generated code the chain keeps only the positions that Oxc maps
itself, so a mapping that is missing or wrong there still fails its spec.

## Known failures

`expectations/oxc.json` lists the specs that fail with Oxc, grouped by cause. A spec is in several
groups when it has several causes. Each group has a category:

- `DIVERGENCE`: Oxc behaves differently, or does not support an option. The groups whose names
  start with `documented-` are deliberate; their reasons name the entry in `known-differences.ts`.
  Others that are deliberate say so.
- `needs-type-checker`: the spec asks for something only type checking gives, or for something
  ngtsc finds in that phase with the directives of the whole program.
- `api-not-applicable`: it tests an ngtsc API Oxc has no counterpart of (docs extraction, the
  indexer, the `xi18n` command, the `TemplateTypeChecker`, reuse of a `ts.Program`).
- `cosmetic`: the output differs only in how the same syntax is printed. There are none: `print.ts`
  should be able to rule them out.

After a fix, `pnpm specs oxc --update` removes what passes now. New failures land in an
`untriaged` group, and runs fail until each has a cause. The first table a run prints counts a spec
once per category, the second one lists how many specs fail for each reason.

## How it runs

`src/prepare.ts` fills `.work` (ignored by git) from the submodule, which stays untouched: the
packages the specs load into their mock file systems, laid out like Bazel's runfiles, and an
esbuild bundle of every spec with the submodule's sources behind `@angular/compiler`. Each worker
process (`src/worker.ts`) runs a share of the specs with Jasmine. Results are written to
`.work/results/<backend>.json`, with the messages and diagnostics of every spec.
