/** What the driver uses of `packages/compiler-cli`. */
export { ngErrorCode } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/diagnostics/index.ts'
export type {
  AbsoluteFsPath,
  FileSystem,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/file_system/index.ts'
export { MockFileSystem } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/file_system/testing/index.ts'
export { AdapterResourceLoader } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/resource/index.ts'
export { NgtscTestCompilerHost } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/testing/src/compiler_host.ts'
export { getRootDirs } from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/ngtsc/util/src/typescript.ts'
export {
  defaultGatherDiagnostics,
  exitCodeFromResult,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/perform_compile.ts'
export type {
  CompilerOptions,
  CustomTransformers,
  Program,
} from '../../../../../crates/oxc_angular_compiler/angular/packages/compiler-cli/src/transformers/api.ts'
