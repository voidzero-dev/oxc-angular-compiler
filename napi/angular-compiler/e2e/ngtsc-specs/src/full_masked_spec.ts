/** Upstream's full compile suite again, without the differences `normalizer.ts` knows about. */
import {
  compileTest,
  type CompileResult,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/test/compliance/test_helpers/compile_test.ts'
import { runTests } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/test/compliance/test_helpers/test_runner.ts'

describe('without documented differences:', () => {
  runTests('full compile', (fs, test): CompileResult => {
    globalThis.masksDocumentedDifferences = true
    return compileTest(fs, test.inputFiles, test.compilerOptions, test.angularCompilerOptions)
  })

  afterEach(() => {
    globalThis.masksDocumentedDifferences = false
  })
})
