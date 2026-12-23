import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

/** The harness's own directory. */
export const HARNESS_DIR = resolve(dirname(fileURLToPath(import.meta.url)), '..')
/** The Angular submodule. Only ever read. */
export const ANGULAR_DIR = resolve(HARNESS_DIR, '../../../../crates/oxc_angular_compiler/angular')
export const PACKAGES_DIR = join(ANGULAR_DIR, 'packages')
export const COMPILER_CLI_DIR = join(PACKAGES_DIR, 'compiler-cli')
export const EXPECTATIONS_DIR = join(HARNESS_DIR, 'expectations')
/** Everything the harness generates. Ignored by git. */
export const WORK_DIR = join(HARNESS_DIR, '.work')
/** The bundled specs, one entry per suite file. */
export const SPECS_DIR = join(WORK_DIR, 'specs')
/** The `node_modules` tree the mock file systems are loaded from, laid out like Bazel runfiles. */
export const RUNFILES_DIR = join(WORK_DIR, 'runfiles')
/** Where the packages in `RUNFILES_DIR` are installed, for the Oxc driver. */
export const PACKAGES_FILE = join(WORK_DIR, 'packages.json')
/** The working directories the suites run in (some of them find their test cases through it). */
export const CWD_DIR = join(WORK_DIR, 'cwd')
/** Machine-readable results, one file per backend. */
export const RESULTS_DIR = join(WORK_DIR, 'results')
