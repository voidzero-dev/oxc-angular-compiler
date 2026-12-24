/** Stands in for the Babel linker in `linked_compile_spec.ts`; see `prepare.ts`. */
import {
  transformSync as babelTransformSync,
  type InputOptions,
  type PluginObject,
} from '@babel/core'
import { linkAngularPackageSync } from '@oxc-angular/vite/api'

import { createEs2015LinkerPlugin as createNgtscLinkerPlugin } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/linker/babel/index.ts'
import { isNgpTestMode } from './oxc_driver.ts'
import { breakJsDocTags } from './print.ts'
import { ANGULAR_VERSION, parseVersion } from './versions.ts'

export { needsLinking } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/linker/index.ts'

/**
 * Makes Babel print strings like it prints the ones a plugin creates, with its own escapes, and
 * the tags of a comment like ngtsc writes them.
 */
const forgetWrittenStrings: PluginObject = {
  pre(file) {
    for (const comment of file.ast.comments ?? []) comment.value = breakJsDocTags(comment.value)
  },
  visitor: {
    StringLiteral(path) {
      path.node.extra = undefined
    },
  },
}

/** The option of the last plugin made: a spec makes one and then links its files with it. */
let linkerJitMode: boolean | undefined

export function createEs2015LinkerPlugin(
  options: Parameters<typeof createNgtscLinkerPlugin>[0],
): unknown {
  linkerJitMode = options.linkerJitMode
  return isNgpTestMode() ? forgetWrittenStrings : createNgtscLinkerPlugin(options)
}

/** Links with Oxc, then has Babel print the result as it prints the real linker's. */
export function transformSync(
  source: string,
  options: InputOptions & { filename: string },
): ReturnType<typeof babelTransformSync> {
  if (!isNgpTestMode()) return babelTransformSync(source, options)
  const { code, map, errors } = linkAngularPackageSync(source, options.filename, {
    angularVersion: parseVersion(ANGULAR_VERSION),
    sourcemap: Boolean(options.sourceMaps),
    linkerJitMode,
  })
  if (errors.length > 0) throw new Error(errors.map(({ message }) => message).join('\n'))
  return babelTransformSync(code, {
    ...options,
    inputSourceMap: map == null ? undefined : JSON.parse(map),
  })
}
