import { globSync } from 'tinyglobby'

import { COMPILER_CLI_DIR, HARNESS_DIR } from './paths.ts'

/**
 * - `ngtsc`: Angular's own compiler. It validates the harness, so every spec must pass.
 * - `oxc`: the same specs with `oxc_angular_compiler` behind them.
 */
export type Backend = 'ngtsc' | 'oxc'

export interface Suite {
  /** `<group>/<spec file without its suffix>`, the key used in results and expectations. */
  name: string
  /** The spec's source file. */
  file: string
  /** The Bazel target the spec belongs to upstream, which decides the packages it can import. */
  runfiles: 'compliance' | 'ngtsc' | 'typecheck'
  /** The directory to run in, relative to `packages/compiler-cli`. */
  cwd: string
  backends: Backend[]
}

const BOTH: Backend[] = ['ngtsc', 'oxc']

const compliance = (name: string, file: string, backends = BOTH): Suite => ({
  name: `compliance/${name}`,
  file,
  runfiles: 'compliance',
  cwd: `test/compliance/${name}`,
  backends,
})

function suitesIn(
  directory: string,
  group: string,
  runfiles: Suite['runfiles'],
  backends: Backend[],
): Suite[] {
  return globSync('**/*spec.ts', { cwd: `${COMPILER_CLI_DIR}/${directory}` })
    .sort()
    .map((file) => ({
      name: `${group}/${file.replace(/[._]spec\.ts$/, '')}`,
      file: `${COMPILER_CLI_DIR}/${directory}/${file}`,
      runfiles,
      cwd: directory,
      backends,
    }))
}

const COMPLIANCE = `${COMPILER_CLI_DIR}/test/compliance`

export const SUITES: Suite[] = [
  compliance('full', `${COMPLIANCE}/full/full_compile_spec.ts`),
  compliance('full-masked', `${HARNESS_DIR}/src/full_masked_spec.ts`),
  compliance('local', `${COMPLIANCE}/local/local_compile_spec.ts`),
  // Upstream compares the partial output through a Bazel golden test, not through a spec.
  compliance('partial', `${HARNESS_DIR}/src/partial_compile_spec.ts`),
  compliance('linked', `${COMPLIANCE}/linked/linked_compile_spec.ts`),
  compliance('declaration-only', `${COMPLIANCE}/declaration-only/declaration_only_emit_spec.ts`),
  ...suitesIn('test/ngtsc', 'ngtsc', 'ngtsc', BOTH),
  ...suitesIn('src/ngtsc/typecheck/test', 'typecheck', 'typecheck', ['ngtsc']),
]
