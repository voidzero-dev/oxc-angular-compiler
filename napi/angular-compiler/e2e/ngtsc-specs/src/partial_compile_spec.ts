import ts from 'typescript'

/**
 * Compares partial compilation with the `GOLDEN_PARTIAL.js` files.
 *
 * Upstream does this in Bazel: it generates the golden file of a directory again and compares the
 * whole file. Here every test case is a spec, compared with its own part of the golden file.
 */
import {
  compileTest,
  getBuildOutputDirectory,
  initMockTestFileSystem,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/test/compliance/test_helpers/compile_test.ts'
import {
  fs as realFs,
  getAllComplianceTests,
  type ComplianceTest,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/test/compliance/test_helpers/get_compliance_tests.ts'
import {
  parseGoldenPartial,
  type PartiallyCompiledFile,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/test/compliance/test_helpers/golden_partials.ts'
import { isNgpTestMode } from './oxc_driver.ts'
import { printGenerated } from './print.ts'
import { PLACEHOLDER_VERSION, PRINTED_VERSION } from './versions.ts'

/** How many files a test case adds to the golden file: the output of its inputs and their imports. */
function countEmittedFiles(test: ComplianceTest): number {
  const files = new Set<string>()
  const visit = (file: string): void => {
    const path = realFs.resolve(test.realTestPath, file)
    if (files.has(path) || path.endsWith('.d.ts')) return
    files.add(path)
    for (const { fileName } of ts.preProcessFile(realFs.readFile(path)).importedFiles) {
      if (!fileName.startsWith('.')) continue
      const imported = realFs.resolve(realFs.dirname(path), fileName.replace(/(\.js)?$/, '.ts'))
      if (realFs.exists(imported)) visit(imported)
    }
  }
  test.inputFiles.forEach(visit)
  const perFile =
    1 +
    (test.compilerOptions?.declaration === false ? 0 : 1) +
    (test.compilerOptions?.sourceMap === true ? 1 : 0)
  return files.size * perFile
}

/**
 * ngtsc puts the string node of an inline `template` in the declaration, so it is quoted as in the
 * source. Oxc prints the value, always in double quotes.
 */
const quoteTemplates: ts.TransformerFactory<ts.SourceFile> = (context) => {
  const visit = (node: ts.Node): ts.Node =>
    ts.isPropertyAssignment(node) &&
    ts.isIdentifier(node.name) &&
    node.name.text === 'template' &&
    ts.isStringLiteralLike(node.initializer)
      ? ts.factory.updatePropertyAssignment(
          node,
          node.name,
          ts.factory.createStringLiteral(node.initializer.text),
        )
      : ts.visitEachChild(node, visit, context)
  return (file) => ts.visitEachChild(file, visit, context)
}

function normalize({ path, content }: PartiallyCompiledFile): PartiallyCompiledFile {
  return {
    path,
    content: path.endsWith('.map') ? content : printGenerated(content, path, [quoteTemplates]),
  }
}

describe('partial compile', () => {
  // Makes names unique, like upstream's test runner does.
  let count = 0
  const byDirectory = Map.groupBy(getAllComplianceTests(), (test) => test.realTestPath)
  for (const [directory, tests] of byDirectory) {
    const goldenPath = realFs.join(directory, 'GOLDEN_PARTIAL.js')
    if (!realFs.exists(goldenPath)) continue
    const golden = parseGoldenPartial(realFs.readFile(goldenPath).replace(/\n$/, ''))
    // A file ends where the line break before the next header starts.
    golden.slice(0, -1).forEach((file) => (file.content = file.content.replace(/\n$/, '')))

    let start = 0
    for (const test of tests) {
      if (test.compilationModeFilter.every((mode) => mode === 'local compile')) continue
      const end = start + countEmittedFiles(test)
      const expected = golden.slice(start, end)
      start = end

      const specify = (name: string, run: () => void) =>
        describe(`[${test.relativePath}]/${count++}`, () => it(name, run))
      specify(test.description, () => {
        const fs = initMockTestFileSystem(test.realTestPath)
        const builtDirectory = getBuildOutputDirectory(fs)
        const { errors, emittedFiles } = compileTest(fs, test.inputFiles, test.compilerOptions, {
          compilationMode: 'partial',
          ...test.angularCompilerOptions,
        })
        expect(errors).toEqual([])
        const actual = emittedFiles.map((path) => ({
          path: fs.relative(builtDirectory, path) as string,
          content: fs.readFile(path),
        }))
        if (!isNgpTestMode()) {
          expect(actual).toEqual(expected)
          return
        }
        const versioned = expected.map(({ path, content }) => ({
          path,
          content: content.replaceAll(
            `version: "${PLACEHOLDER_VERSION}"`,
            `version: "${PRINTED_VERSION}"`,
          ),
        }))
        expect(actual.map(normalize)).toEqual(versioned.map(normalize))
      })
    }
    it(`[${tests[0].relativePath}] GOLDEN_PARTIAL.js has no other files`, () => {
      expect(golden.length).toBe(start)
    })
  }
})
