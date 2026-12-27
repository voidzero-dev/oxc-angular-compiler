/**
 * Records what `ngc` says about tsconfigs: errors in them, in the options of TypeScript and in
 * those of Angular, and which files and modules a program has because of them.
 */
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')

/** Where the files of a case are for its golden file. */
const PROJECT = '/project'

/** Files that most cases have: one with an error that shows that it was checked. */
const MAIN = { 'main.ts': `export const main: string = 1;\n` }
const LIBRARY = {
  'src/lib/value.ts': 'export const value: number = 1;\n',
  'src/main.ts': `import {value} from 'lib/value';\nexport const text: string = value;\n`,
}

/** A case with these compiler options. */
const options = (compilerOptions, files = MAIN) => ({
  'tsconfig.json': {
    compilerOptions,
    files: Object.keys(files).filter((name) => name.endsWith('main.ts')),
  },
  ...files,
})
/** A case with these options of Angular. */
const angular = (angularCompilerOptions, compilerOptions) => ({
  'tsconfig.json': { compilerOptions, angularCompilerOptions, files: ['main.ts'] },
  ...MAIN,
})
const STRICT = { strictTemplates: true }
/** Packages that export a class, a function or an object with `export =`, and all imports of them. */
const EXPORT_EQUALS = {
  'node_modules/zip/package.json': { name: 'zip' },
  'node_modules/zip/index.d.ts': `interface Zip { load(file: string): Promise<Zip>; }
declare var Zip: { new (): Zip; (): Zip };
export = Zip;
`,
  'node_modules/run/package.json': { name: 'run' },
  'node_modules/run/index.d.ts': `declare function run(then: (a: number) => void): string;
export = run;
`,
  'node_modules/named/package.json': { name: 'named' },
  'node_modules/named/index.d.ts': `declare function named(then: (a: number) => void): string;
declare namespace named { const version: string; interface Options { a: string } }
export = named;
`,
  'node_modules/common/package.json': { name: 'common', type: 'commonjs' },
  'node_modules/common/index.d.ts': `declare function common(then: (a: number) => void): string;
declare namespace common { const version: string }
export = common;
`,
  'node_modules/object/package.json': { name: 'object' },
  'node_modules/object/index.d.ts': `declare const object: { a: number; default: string };
export = object;
`,
  'node_modules/module/package.json': { name: 'module' },
  'node_modules/module/index.d.ts': `export const a: number;
export default function f(): void;
`,
  'node_modules/user/package.json': { name: 'user' },
  'node_modules/user/index.d.ts': `import * as named from 'named';
import * as Zip from 'zip';
export declare const again: typeof named;
export declare const Again: typeof Zip;
`,
  'data.json': '{ "one": { "a": 1 }, "two": { "a": 2 } }',
  'ambient.d.ts': `declare module 'ambient' {
  import * as named from 'named';
  export = named;
}
`,
  'main.ts': `import * as Zip from 'zip';
import * as run from 'run';
import * as named from 'named';
import * as common from 'common';
import * as object from 'object';
import * as module from 'module';
import * as ambient from 'ambient';
import * as missing from 'missing';
import * as data from './data.json';
import { one } from './data.json';
import { again, Again } from 'user';
export * as space from 'run';
export { other } from 'run';
new Zip().load('a').then((a) => a.wrong);
Zip().load('b').then((a) => a.wrong);
run((a) => a.wrong);
named((a) => a.wrong);
named.version.wrong;
export const options: named.Options = { a: 1 };
common((a) => a.wrong);
common.version.wrong;
object.a.wrong;
module.a.wrong;
module.default(1);
module();
ambient((a) => a.wrong);
missing((a) => a);
again((a) => a.wrong);
new Again().load('').then((a) => a.wrong);
data.one.wrong;
one.wrong;
data as Record<string, { a: number }>;
data as { one: string };
`,
  'ignored.ts': `// @ts-expect-error
import * as run from 'run';
run((a) => a.wrong);
`,
}
const exportEquals = (compilerOptions) => ({
  'tsconfig.json': {
    compilerOptions: { target: 'es2022', types: [], strict: true, ...compilerOptions },
    files: ['main.ts', 'ignored.ts', 'ambient.d.ts'],
  },
  ...EXPORT_EQUALS,
})
/** A project with components inside and outside of its directory, and an error in each template. */
const components = (compilerOptions, others) => ({
  'app/tsconfig.json': {
    compilerOptions,
    angularCompilerOptions: STRICT,
    files: ['main.ts'],
    ...others,
  },
  'app/main.ts': `import {Component} from '@angular/core';
import {Lib} from '../lib/lib';
@Component({selector: 'app-main', template: '<lib-lib />{{ inMain }}', imports: [Lib]})
export class Main {}
`,
  'lib/lib.ts': `import {Component} from '@angular/core';
@Component({selector: 'lib-lib', template: '{{ inLib }}'})
export class Lib {}
`,
  'node_modules/@angular/core/index.d.ts': 'export declare const Component: any;\n',
})

const CONFIGS = {
  // -------------------------------------------------------------------- the file
  'no tsconfig': MAIN,
  'an empty file': { 'tsconfig.json': '', ...MAIN },
  'an empty object': { 'tsconfig.json': {}, ...MAIN },
  'no object': { 'tsconfig.json': '[1, 2]', ...MAIN },
  'comments and commas': {
    'tsconfig.json': `// one\n{ /* two */ "files": ["main.ts",], }\n`,
    ...MAIN,
  },
  'an error of the syntax': { 'tsconfig.json': `{\n  "files": ["main.ts"\n}\n`, ...MAIN },
  'a byte order mark': { 'tsconfig.json': `\ufeff{"files": ["main.ts"]}`, ...MAIN },
  'no files': { 'tsconfig.json': { files: [] }, ...MAIN },
  'no file for include': { 'tsconfig.json': { include: ['nothing/**/*'] }, ...MAIN },
  'a file that is missing': { 'tsconfig.json': { files: ['main.ts', 'missing.ts'] }, ...MAIN },
  'a file with another extension': {
    'tsconfig.json': { files: ['main.ts', 'data.txt'] },
    'data.txt': 'text',
    ...MAIN,
  },
  'include and exclude': {
    'tsconfig.json': { include: ['src/**/*'], exclude: ['**/*.spec.ts'] },
    'src/a.ts': MAIN['main.ts'],
    'src/a.spec.ts': MAIN['main.ts'],
    'src/deep/b.tsx': MAIN['main.ts'],
    'src/c.d.ts': 'declare const c: Missing;',
    'src/node_modules/d.ts': MAIN['main.ts'],
    'other.ts': MAIN['main.ts'],
  },
  'patterns that are wrong': { 'tsconfig.json': { include: ['**', '../**/..'] }, ...MAIN },
  'lists of another type': { 'tsconfig.json': { files: 'main.ts', include: [1] }, ...MAIN },
  'compiler options of another type': { 'tsconfig.json': { compilerOptions: 'x' }, ...MAIN },

  // ----------------------------------------------------------------------- extends
  extends: {
    'tsconfig.json': {
      extends: './config/base',
      compilerOptions: { noImplicitAny: false },
      files: ['main.ts'],
    },
    'config/base.json': { extends: './strict.json', compilerOptions: { noImplicitAny: true } },
    'config/strict.json': { compilerOptions: { strict: true, noUnusedLocals: true } },
    'main.ts': `export function main(parameter) {\n  const unused: string = null;\n}\n`,
  },
  'extends a list': {
    'tsconfig.json': { extends: ['./a.json', './b.json'], files: ['main.ts'] },
    'a.json': { compilerOptions: { noUnusedLocals: true, noUnusedParameters: true } },
    'b.json': { compilerOptions: { noUnusedLocals: false } },
    'main.ts': `export function main(parameter: string) {\n  const unused = 1;\n}\n`,
  },
  'extends a package': {
    'tsconfig.json': { extends: 'config/base.json', files: ['main.ts'] },
    'node_modules/config/package.json': { name: 'config', version: '1.0.0' },
    'node_modules/config/base.json': { compilerOptions: { noUnusedLocals: true } },
    'main.ts': `export function main() {\n  const unused = 1;\n}\n`,
  },
  'extends a file that is missing': {
    'tsconfig.json': { extends: './missing.json', files: ['main.ts'] },
    ...MAIN,
  },
  'extends a package that is missing': {
    'tsconfig.json': { extends: 'missing/tsconfig.json', files: ['main.ts'] },
    ...MAIN,
  },
  'extends lists that are null here': {
    'tsconfig.json': { extends: './config/first.json', files: null, include: null, exclude: null },
    'config/first.json': { extends: './second.json', include: null, exclude: ['../src/not.ts'] },
    'config/second.json': {
      files: ['../main.ts'],
      include: ['../src'],
      exclude: ['../src/yes.ts'],
    },
    'src/yes.ts': 'export const yes: string = 1;\n',
    'src/not.ts': 'export const not: string = 1;\n',
    ...MAIN,
  },
  'lists that are null': {
    'tsconfig.json': { files: null, include: null, exclude: null },
    ...MAIN,
  },
  'files that are null and nothing to include': {
    'tsconfig.json': { files: null, include: ['none/*.ts'] },
    ...MAIN,
  },
  'files that are null elsewhere and nothing to include': {
    'tsconfig.json': { extends: './base.json', include: ['none/*.ts'] },
    'base.json': { files: null },
    ...MAIN,
  },
  'lists that are null behind comments': {
    'tsconfig.json': `{
  "extends": "./config/base.json",
  "include": /* later */ null,
  "exclude" /* none: */ : // "exclude": []
    null,
}`,
    'config/base.json': { include: ['../src'], exclude: ['../src/not.ts'] },
    'src/yes.ts': 'export const yes: string = 1;\n',
    'src/not.ts': 'export const not: string = 1;\n',
    ...MAIN,
  },
  'lists of other names and lists that are there twice': {
    'tsconfig.json': `{
  "extends": "./config/base.json",
  "f\\u0069les": null,
  "include": ["main.ts"], "include": null,
  "exclude": null, "exclude": ["src/not.ts"],
}`,
    'config/base.json': `{
  "files": ["../src/yes.ts"],
  "include": null, "include": ["../src"],
  "exclude": ["../src"], "exclude": null
}`,
    'src/yes.ts': 'export const yes: string = 1;\n',
    'src/not.ts': 'export const not: string = 1;\n',
    'src/other.ts': 'export const other: string = 1;\n',
    ...MAIN,
  },
  'null in other objects than the tsconfig': {
    'tsconfig.json': {
      extends: './base.json',
      typeAcquisition: { include: null, exclude: null },
      angularCompilerOptions: { files: null },
      references: [{ path: './none', include: null }],
      something: '"include": null',
      include: ['main.ts'],
    },
    'base.json': { typeAcquisition: { enable: false, include: null }, files: null },
    ...MAIN,
  },
  'null for an option that is the name of a list': {
    'tsconfig.json': { compilerOptions: { include: null }, files: ['main.ts'] },
    ...MAIN,
  },
  'null for a path that is the name of a list': {
    'tsconfig.json': { compilerOptions: { paths: { exclude: null } }, files: ['main.ts'] },
    ...MAIN,
  },
  'errors behind a list that is null': {
    'tsconfig.json': { extends: ['./first.json', './second.json'] },
    'first.json': `\uFEFF{
  // The list: \u{1F4C4}
  "include": /* \u{1F4C4} */ null, "compilerOptions": { "strikt": true }
}`,
    'second.json': `{ "files": null, "exclude": null "compilerOptions": {} }`,
    ...MAIN,
  },
  'a syntax error behind a list that is null': {
    'tsconfig.json': '{ "include": null "files": ["main.ts"] }',
    ...MAIN,
  },
  'extends something of another type': {
    'tsconfig.json': { extends: 1, files: ['main.ts'] },
    ...MAIN,
  },
  'extends nothing': { 'tsconfig.json': { extends: '', files: ['main.ts'] }, ...MAIN },
  'extends a file with an error': {
    'tsconfig.json': { extends: './base.json', files: ['main.ts'] },
    'base.json': '{ "compilerOptions": { "strict": tru } }',
    ...MAIN,
  },
  'options of Angular in a file that is extended': {
    'tsconfig.json': {
      extends: ['./a.json', './b.json'],
      angularCompilerOptions: { extendedDiagnostics: { defaultCategory: 'nothing' } },
      files: ['main.ts'],
    },
    'a.json': { angularCompilerOptions: { strictTemplates: true } },
    'b.json': {
      extends: './c.json',
      angularCompilerOptions: { extendedDiagnostics: { checks: { missing: 'error' } } },
    },
    'c.json': { angularCompilerOptions: { strictTemplates: false } },
    ...MAIN,
  },

  // --------------------------------------------------------- options that are wrong
  'an unknown option': options({ stict: true, somethingElse: 1 }),
  'options with values of another type': options({
    strict: 'yes',
    target: 2022,
    lib: 'es2022',
    paths: [],
    outDir: true,
    maxNodeModuleJsDepth: 'x',
  }),
  'options with unknown values': options({
    target: 'es2099',
    module: 'nothing',
    moduleResolution: 'nothing',
    jsx: 'nothing',
    lib: ['es2099'],
  }),
  'options that are null': options({ strict: null, target: null, paths: null, lib: null }),
  'options for the command line': options({ project: '.', build: true, help: true, version: true }),
  'the letters of names': options({ STRICT: false, Target: 'ES2022', module: 'ESNext' }),
  'options that need others': options({
    emitDecoratorMetadata: true,
    declarationMap: true,
    exactOptionalPropertyTypes: true,
    strict: false,
    inlineSources: true,
    allowImportingTsExtensions: true,
    checkJs: true,
  }),
  'options against each other': options({
    sourceMap: true,
    inlineSourceMap: true,
    isolatedModules: true,
    verbatimModuleSyntax: true,
    module: 'commonjs',
    moduleResolution: 'bundler',
    composite: true,
    declaration: false,
    noLib: true,
    lib: ['es2022'],
  }),
  'types that are missing': options({ types: ['missing'] }),
  types: {
    'tsconfig.json': { compilerOptions: { types: ['known'] }, files: ['main.ts'] },
    'node_modules/@types/known/index.d.ts': 'declare const known: number;\n',
    'node_modules/@types/other/index.d.ts': 'declare const other: number;\n',
    'main.ts': 'export const a: string = known;\nexport const b: string = other;\n',
  },
  'all types': {
    'tsconfig.json': { files: ['main.ts'] },
    'node_modules/@types/known/index.d.ts': 'declare const known: number;\n',
    'main.ts': 'export const a: string = known;\n',
  },
  'types from other directories': {
    'tsconfig.json': {
      compilerOptions: { typeRoots: ['typings'], types: ['own'] },
      files: ['main.ts'],
    },
    'typings/own/index.d.ts': 'declare const own: number;\n',
    'main.ts': 'export const a: string = own;\n',
  },
  'a library without the DOM': options(
    { lib: ['es2022'] },
    { 'main.ts': 'export const a: Document = 1;\nexport const b: Map<string, string> = 1;\n' },
  ),
  'no library': options({ noLib: true }),

  // ---------------------------------------------------- options that TypeScript 7 removed
  baseUrl: options({ baseUrl: './src' }, LIBRARY),
  'baseUrl without the error': options({ baseUrl: 'src', ignoreDeprecations: '6.0' }, LIBRARY),
  'baseUrl and paths': options(
    { baseUrl: './src', ignoreDeprecations: '6.0', paths: { '@app/*': ['lib/*', './other/*'] } },
    {
      ...LIBRARY,
      'src/other/value.ts': 'export const value: string = "";\n',
      'src/other/second.ts': 'export const second: number = 2;\n',
      'src/main.ts': `import {value} from '@app/value';
import {second} from '@app/second';
import {value as again} from 'lib/value';
import {missing} from '@app/missing';
export const texts: string[] = [value, second, again, missing];
`,
    },
  ),
  'baseUrl in a file that is extended': {
    'tsconfig.json': { extends: './config/base.json', files: ['src/main.ts'] },
    'config/base.json': {
      compilerOptions: {
        baseUrl: '../src',
        ignoreDeprecations: '6.0',
        paths: { '@lib/*': ['lib/*'] },
      },
    },
    ...LIBRARY,
    'src/main.ts': `import {value} from '@lib/value';\nexport const text: string = value;\n`,
  },
  'baseUrl before a package': options(
    { baseUrl: '.', ignoreDeprecations: '6.0' },
    {
      'library/index.ts': 'export const from: "baseUrl" = "baseUrl";\n',
      'node_modules/library/index.d.ts': 'export declare const from: "package";\n',
      'node_modules/other/index.d.ts': 'export declare const from: "package";\n',
      'main.ts': `import {from} from 'library';
import {from as other} from 'other';
export const values: number[] = [from, other];
`,
    },
  ),
  'paths for all names with baseUrl': options(
    { baseUrl: '.', ignoreDeprecations: '6.0', paths: { '*': ['typings/*'] } },
    {
      'typings/a.d.ts': 'export declare const a: number;\n',
      'b.ts': 'export const b: number = 1;\n',
      'main.ts': `import {a} from 'a';\nimport {b} from 'b';\nexport const texts: string[] = [a, b];\n`,
    },
  ),
  'paths without baseUrl': options(
    { paths: { '@lib/*': ['./src/lib/*'], '@bad/*': ['src/lib/*'] } },
    {
      ...LIBRARY,
      'src/main.ts': `import {value} from '@lib/value';
import {value as bad} from '@bad/value';
export const texts: string[] = [value, bad];
`,
    },
  ),
  'paths that are wrong': options({
    paths: { 'a/*/*': ['./x'], b: [], c: './x', d: [1], 'e/*': ['./*/*'] },
  }),
  'paths with values of other types': options({
    paths: { a: ['./x', 1.5, true, ['./y'], {}], b: [false, './z'] },
  }),
  'moduleResolution node': options(
    { module: 'esnext', moduleResolution: 'node' },
    {
      'node_modules/library/package.json': {
        name: 'library',
        types: './index.d.ts',
        exports: { '.': { types: './other.d.ts' } },
      },
      'node_modules/library/index.d.ts': 'export declare const from: "types";\n',
      'node_modules/library/other.d.ts': 'export declare const from: "exports";\n',
      'node_modules/library/deep.d.ts': 'export declare const deep: number;\n',
      'main.ts': `import {from} from 'library';
import {deep} from 'library/deep';
export const values: boolean[] = [from, deep];
`,
    },
  ),
  'moduleResolution classic': options({ module: 'esnext', moduleResolution: 'classic' }),
  'moduleResolution node with options of others': options({
    module: 'esnext',
    moduleResolution: 'node10',
    resolvePackageJsonExports: true,
    resolvePackageJsonImports: true,
    customConditions: ['development'],
    ignoreDeprecations: '6.0',
  }),
  'the module resolution of AMD with options of others': options({
    module: 'amd',
    resolvePackageJsonExports: true,
    resolvePackageJsonImports: true,
    customConditions: ['development'],
    ignoreDeprecations: '6.0',
  }),
  'target ES5': options(
    { target: 'es5' },
    { 'main.ts': 'export const a: Document = 1;\nexport const b = new Map<string, string>();\n' },
  ),
  'target ES5 without the error': options(
    { target: 'es5', module: 'esnext', ignoreDeprecations: '6.0' },
    {
      'main.ts': `export const document: Document = 1;
export const texts: string = [1].map((it) => it);
export const inWorker: string = importScripts('a');
export const host: string = WScript.Echo('a');
export const after: Map<string, string> = 1;
`,
    },
  ),
  'target ES3': options({ target: 'es3' }),
  'target ES3 with other options': options({
    target: 'es3',
    downlevelIteration: true,
    noImplicitUseStrict: true,
    sourceRoot: 'source',
  }),
  'module AMD': options({ module: 'amd' }),
  'module UMD': options({ module: 'umd', ignoreDeprecations: '6.0' }),
  'module System': options({ module: 'system' }),
  outFile: options({ outFile: './all.js', module: 'amd' }),
  'outFile with another module': options({
    outFile: './all.js',
    module: 'es2022',
    ignoreDeprecations: '6.0',
  }),
  'outFile with declarations of another module': options({
    outFile: './all.js',
    module: 'es2022',
    declaration: true,
    emitDeclarationOnly: true,
    ignoreDeprecations: '6.0',
  }),
  'outFile with declarations of another module and the option for it': angular(
    { _experimentalAllowEmitDeclarationOnly: true },
    {
      outFile: './all.js',
      module: 'es2022',
      declaration: true,
      emitDeclarationOnly: true,
      ignoreDeprecations: '6.0',
    },
  ),
  'outFile with isolatedModules': options({
    outFile: './all.js',
    module: 'amd',
    isolatedModules: true,
    ignoreDeprecations: '6.0',
  }),
  'outFile with verbatimModuleSyntax and declarationDir': options({
    outFile: './all.js',
    module: 'es2022',
    isolatedModules: true,
    verbatimModuleSyntax: true,
    declaration: true,
    declarationDir: 'types',
  }),
  'isolatedModules without modules': options({
    target: 'es5',
    module: 'none',
    isolatedModules: true,
    ignoreDeprecations: '6.0',
  }),
  'isolatedModules without modules for a newer target': options({
    target: 'es2015',
    module: 'none',
    isolatedModules: true,
    ignoreDeprecations: '6.0',
  }),
  'other removed options': options({
    alwaysStrict: false,
    esModuleInterop: false,
    allowSyntheticDefaultImports: false,
    downlevelIteration: true,
  }),
  'other removed options without the error': options({
    alwaysStrict: false,
    esModuleInterop: false,
    allowSyntheticDefaultImports: false,
    downlevelIteration: true,
    ignoreDeprecations: '6.0',
  }),
  'ignoreDeprecations of TypeScript 5': options({ baseUrl: '.', ignoreDeprecations: '5.0' }),
  'ignoreDeprecations of TypeScript 7': options({ baseUrl: '.', ignoreDeprecations: '7.0' }),
  'options that TypeScript 5.5 removed': options({
    charset: 'utf8',
    keyofStringsOnly: true,
    noImplicitUseStrict: true,
    noStrictGenericChecks: true,
    out: 'x.js',
    suppressExcessPropertyErrors: true,
    suppressImplicitAnyIndexErrors: true,
    importsNotUsedAsValues: 'error',
    preserveValueImports: true,
  }),

  'options that TypeScript 5.5 removed without an effect': options({
    charset: '',
    keyofStringsOnly: false,
    noImplicitUseStrict: false,
    noStrictGenericChecks: false,
    out: null,
    suppressExcessPropertyErrors: false,
    suppressImplicitAnyIndexErrors: false,
    importsNotUsedAsValues: 'remove',
    preserveValueImports: null,
  }),
  'options that TypeScript 5.5 removed with wrong values': options({
    charset: 1,
    keyofStringsOnly: 'true',
    importsNotUsedAsValues: 'all',
    preserveValueImports: 1,
  }),
  'options that TypeScript 5.5 removed in a file that is extended': {
    'tsconfig.json': {
      extends: ['./base.json', './other.json'],
      compilerOptions: { suppressImplicitAnyIndexErrors: false, preserveValueImports: true },
      files: ['main.ts'],
    },
    'base.json': {
      compilerOptions: {
        suppressImplicitAnyIndexErrors: true,
        keyofStringsOnly: true,
        noStrictGenericChecks: true,
        importsNotUsedAsValues: 'error',
      },
    },
    'other.json': {
      compilerOptions: { keyofStringsOnly: false, importsNotUsedAsValues: 'Preserve' },
    },
    ...MAIN,
  },
  'wrong options in files that are extended': {
    'tsconfig.json': { extends: ['./a.json', './b.json'], files: ['main.ts'] },
    'a.json': `{
  // Ä comment
  "extends": "",
  "compilerOptions": {
    "nope": true, "strictt": 1,
    "strict": "yes", "target": "es4",
    "lib": ["dom", "es4"],
    "charSet": "a"
  }
}`,
    'b.json': `{ "compilerOptions": {
  "charset": 1, "keyofStringsOnly": "a", "importsNotUsedAsValues": "all",
  "deduplicatePackages": true, "target": "es2026", "module": "", "lib": ["es2026", "", "dom"]
} }`,
    ...MAIN,
  },
  'options of TypeScript 7': options({ deduplicatePackages: true, stableTypeOrdering: true }),
  'values of TypeScript 7': options({ target: 'es2026', lib: ['dom', 'es2026', 'es2026.math'] }),

  // --------------------------------------------------------------------- the program
  'project references': {
    'tsconfig.json': { references: [{ path: './library' }], files: ['main.ts'] },
    'library/tsconfig.json': {
      compilerOptions: { composite: true, outDir: '../dist' },
      files: ['index.ts'],
    },
    'library/index.ts': 'export const library: number = "";\n',
    'main.ts': `import {library} from './library/index';\nexport const text: string = library;\n`,
  },
  'project references that are wrong': {
    'tsconfig.json': {
      references: [{ path: './missing' }, { path: '.' }, {}, 1],
      files: ['main.ts'],
    },
    ...MAIN,
  },
  'errors in declaration files': {
    'tsconfig.json': { compilerOptions: { skipLibCheck: false }, files: ['main.ts', 'own.d.ts'] },
    'own.d.ts': 'declare const own: Missing;\n',
    ...MAIN,
  },
  'no errors in declaration files': {
    'tsconfig.json': { compilerOptions: { skipLibCheck: true }, files: ['main.ts', 'own.d.ts'] },
    'own.d.ts': 'declare const own: Missing;\n',
    ...MAIN,
  },
  JavaScript: {
    'tsconfig.json': {
      compilerOptions: { allowJs: true, checkJs: true, noEmit: true },
      files: ['main.ts', 'script.js'],
    },
    'script.js': '/** @type {string} */\nexport const text = 1;\n',
    ...MAIN,
  },
  'JavaScript without checks': {
    'tsconfig.json': { compilerOptions: { allowJs: true, noEmit: true }, include: ['*'] },
    'script.js': '/** @type {string} */\nexport const text = 1;\n',
    ...MAIN,
  },
  JSON: options(
    { resolveJsonModule: true },
    {
      'data.json': '{"value": 1}',
      'main.ts': `import data from './data.json';\nexport const text: string = data.value;\n`,
    },
  ),
  'an import of nothing': options(
    {},
    { 'main.ts': `import {a} from './missing';\nimport b from 'missing';\nexport {a, b};\n` },
  ),
  'modules with export =': exportEquals({ module: 'es2022', moduleResolution: 'bundler' }),
  'modules with export = without esModuleInterop': exportEquals({
    module: 'es2022',
    moduleResolution: 'bundler',
    esModuleInterop: false,
    ignoreDeprecations: '6.0',
  }),
  'modules with export = without esModuleInterop, for CommonJS': exportEquals({
    module: 'commonjs',
    moduleResolution: 'node10',
    esModuleInterop: false,
    ignoreDeprecations: '6.0',
  }),
  'modules with export = without esModuleInterop, for Node.js': exportEquals({
    module: 'nodenext',
    esModuleInterop: false,
    ignoreDeprecations: '6.0',
  }),
  'modules with export = without esModuleInterop, in an ES module of Node.js': {
    ...exportEquals({ module: 'nodenext', esModuleInterop: false, ignoreDeprecations: '6.0' }),
    'package.json': { type: 'module' },
  },
  'names of files that differ in their letters': options(
    {},
    {
      'Other.ts': 'export const other: number = 1;\n',
      'main.ts': `import {other} from './Other';\nexport const text: string = other;\n`,
    },
  ),
  'errors of the syntax': options(
    {},
    { 'main.ts': 'export const main: string = ;\nexport const other: string = 1;\nfunction (\n' },
  ),
  'characters outside of ASCII': options(
    {},
    { 'main.ts': `/* \u00e9 \u{1f600} */ export const main: string = '\u{1f600}'.length;\n` },
  ),
  'modules with extensions': {
    'tsconfig.json': { compilerOptions: { module: 'nodenext' }, include: ['*'] },
    'package.json': { type: 'commonjs' },
    'a.mts': 'export const a: string = 1;\n',
    'b.cts': `import {a} from './a.mjs';\nexport const b: number = a;\n`,
    'c.ts': `import {a} from './a.mjs';\nexport const c: number = a;\n`,
  },

  // ---------------------------------------------------- the check files of components
  'sources outside of rootDir that only declaration files import': {
    'app/tsconfig.json': {
      compilerOptions: { outDir: 'out', skipLibCheck: true, types: [] },
      include: ['*'],
    },
    'app/main.ts': `import {Api} from './api';\nexport const text: string = {} as Api;\n`,
    'app/api.d.ts': `import type {Lib} from '../lib/lib';\nexport interface Api { lib: Lib }\n`,
    'lib/lib.ts': 'export interface Lib { a: 1 }\n',
  },
  'sources that only declaration files import, in a composite project': {
    'app/tsconfig.json': {
      compilerOptions: { composite: true, outDir: 'out', skipLibCheck: true, types: [] },
      files: ['main.ts', 'api.d.ts'],
    },
    'app/main.ts': `import {Api} from './api';\nexport const text: string = {} as Api;\n`,
    'app/api.d.ts': `import type {Lib} from '../lib/lib';
import type {Own} from './own';
export interface Api { lib: Lib; own: Own }
`,
    'app/own.ts': 'export interface Own { a: 1 }\n',
    'lib/lib.ts': 'export interface Lib { a: 1 }\n',
  },
  'components without rootDir': components({}),
  'components without rootDir and noEmit': components({ noEmit: true }),
  'components without rootDir and outDir': components({ outDir: '../dist' }),
  'components with another rootDir': components({ rootDir: '.' }),
  'components with another rootDir and noEmit': components({ rootDir: '.', noEmit: true }),
  'an error in a component outside of rootDir': {
    ...components({ rootDir: '.' }),
    'lib/lib.ts': `import {Component} from '@angular/core';
@Component({selector: 'lib-lib', template: ''})
export class Lib {
  text: string = 1;
}
`,
  },
  'all components with another rootDir': components(
    { rootDir: '.' },
    { files: ['main.ts', '../lib/lib.ts'] },
  ),
  'components with rootDir': components({ rootDir: '..', noEmit: true }),
  'components of a composite project': components({ composite: true, rootDir: '..' }),
  'components of a composite project without rootDir': components({ composite: true }),
  'all components of a composite project': components(
    { composite: true, rootDir: '..' },
    { files: ['main.ts', '../lib/lib.ts'] },
  ),
  'an error in a class with an explanation and a link': {
    ...components({}),
    'lib/lib.ts': `import {Component} from '@angular/core';
interface Service {}
@Component({selector: 'lib-lib', template: ''})
export class Lib {
  constructor(service: Service) {}
}
`,
  },
  'a component outside of rootDir that is not checked': {
    ...components({ rootDir: '.' }),
    'lib/lib.ts': `// @ts-nocheck
import {Component} from '@angular/core';
@Component({selector: 'lib-lib', template: '{{ inLib }}'})
export class Lib {}
`,
  },
  'components with declarations': components({ declaration: true, rootDir: '..' }),

  // -------------------------------------------------------------- the options of Angular
  'extended diagnostics without strict templates': angular({
    strictTemplates: false,
    extendedDiagnostics: {},
  }),
  'extended diagnostics without a word on strict templates': angular({ extendedDiagnostics: {} }),
  'an unknown default category': angular({
    ...STRICT,
    extendedDiagnostics: { defaultCategory: 'does-not-exist' },
  }),
  'unknown checks and categories': angular({
    ...STRICT,
    extendedDiagnostics: {
      checks: { doesNotExist: 'warning', invalidBananaInBox: 'nothing', another: 'one' },
    },
  }),
  'extended diagnostics of another type': angular({
    ...STRICT,
    extendedDiagnostics: { defaultCategory: 1, checks: { invalidBananaInBox: true } },
  }),
  'the letters of extended diagnostics': angular({
    ...STRICT,
    extendedDiagnostics: { defaultCategory: 'Error', checks: { InvalidBananaInBox: 'error' } },
  }),
  emitDeclarationOnly: angular({}, { declaration: true, emitDeclarationOnly: true }),
  'emitDeclarationOnly of an experiment': angular(
    { _experimentalAllowEmitDeclarationOnly: true },
    { declaration: true, emitDeclarationOnly: true },
  ),
  'flatModuleOutFile with one file': angular({
    flatModuleOutFile: 'flat.js',
    flatModuleId: 'flat',
  }),
  'flatModuleOutFile with files': {
    'tsconfig.json': {
      angularCompilerOptions: { flatModuleOutFile: 'flat.js' },
      files: ['a.ts', 'b.ts'],
    },
    'a.ts': 'export {};\n',
    'b.ts': 'export {};\n',
  },
  'flatModuleOutFile with an index': {
    'tsconfig.json': {
      angularCompilerOptions: { flatModuleOutFile: 'flat.js' },
      files: ['a.ts', 'index.ts'],
    },
    'a.ts': 'export {};\n',
    'index.ts': 'export {};\n',
  },
  'unknown options of Angular': angular({ strictTemplate: true, something: { else: 1 } }),
}

/** Records all of them. */
function recordConfigs(recorder) {
  const ng = recorder.load('compiler-cli/index.ts')
  const compile = recorder.load('compiler-cli/src/perform_compile.ts')
  const { performCompilation } = recorder.unhooked
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'oxc-angular-configs-')))
  const project = root + PROJECT
  const { describer } = recorder
  // Without the stack of an error.
  const relative = (text) => text.replaceAll(project, PROJECT).replace(/\n {4}at .*/g, '')
  describer.relative = relative
  describer.relativeText = relative
  const cases = []
  try {
    for (const [name, files] of Object.entries(CONFIGS)) {
      fs.rmSync(project, { recursive: true, force: true })
      fs.mkdirSync(project, { recursive: true })
      const texts = []
      for (const [file, contents] of Object.entries(files)) {
        const text = typeof contents === 'string' ? contents : JSON.stringify(contents, null, 2)
        fs.mkdirSync(path.dirname(path.join(project, file)), { recursive: true })
        fs.writeFileSync(path.join(project, file), text)
        texts.push([`${PROJECT}/${file}`, text])
      }
      // As `main` of `ngc -p tsconfig.json` in the directory of the project.
      const directory = files['app/tsconfig.json'] ? `${project}/app` : project
      const { options, rootNames, errors } = ng.readConfiguration(
        path.join(directory, 'tsconfig.json'),
        {},
      )
      let diagnostics = errors
      if (errors.length === 0) {
        const host = ng.createCompilerHost({ options })
        host.writeFile = () => {}
        const emitCallback = () => ({ emitSkipped: true, diagnostics: [], emittedFiles: [] })
        diagnostics = performCompilation({ rootNames, options, host, emitCallback }).diagnostics
      }
      const output = compile.formatDiagnostics(diagnostics, {
        getCurrentDirectory: () => directory,
        getCanonicalFileName: (file) => file,
        getNewLine: () => '\n',
      })
      cases.push({
        name,
        directory: relative(directory),
        files: texts,
        roots: rootNames.map(relative),
        errors: errors.length,
        shims: [],
        sources: [],
        exitCode: compile.exitCodeFromResult(diagnostics),
        all: diagnostics.map((diagnostic) => describer.diagnostic(diagnostic)),
        output: relative(output),
      })
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true })
  }
  return cases
}

module.exports = { recordConfigs }
