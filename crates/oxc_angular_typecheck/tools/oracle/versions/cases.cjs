/**
 * Small projects that show what has changed between the versions. `changes` names the variants of
 * `Change` in `oxc_angular_binder` that a project depends on: the test turns each of them around,
 * and expects to see it.
 */

/** A file with a component. `rest` can have `imports`, `body`, `before` and other `metadata`. */
function component(template, { imports = '', body = '', before = '', metadata = '' } = {}) {
  return `import {
  AnimationCallbackEvent, Component, CUSTOM_ELEMENTS_SCHEMA, Directive, EventEmitter, HostListener,
  Input, Output, Pipe, TemplateRef, input, signal,
} from '@angular/core';
import { NgForOf, NgIf } from '@angular/common';
${before}
@Component({
  selector: 'app-main',${metadata}
  imports: [${imports}],
  template: \`${template}\`,
})
export class Main {
  ${body}
}
`
}

/** Imports of all kinds, in a file of each kind. */
const importsWithModes = (type, options) => {
  const files = {
    'package.json': `{ "type": "${type}" }`,
    'promise.d.ts': `interface PromiseLike<T> { then(done: (value: T) => void): void; }
interface PromiseConstructor { new <T>(run: (done: (value: T) => void) => void): Promise<T>; }
declare const Promise: PromiseConstructor;
interface ImportAttributes { [name: string]: string; }
`,
    'node_modules/dual/package.json': `{ "name": "dual", "version": "1.0.0", "exports": { ".": {
  "import": { "types": "./import.d.mts" }, "require": { "types": "./require.d.cts" } } } }`,
    'node_modules/dual/import.d.mts': 'export declare const from: { import: 1 };\n',
    'node_modules/dual/require.d.cts': 'export declare const from: { require: 1 };\n',
    'node_modules/modern/package.json': `{ "name": "modern", "version": "1.0.0",
  "types": "./index.d.ts", "exports": { ".": { "import": "./index.mjs" } } }`,
    'node_modules/modern/index.d.ts': 'export declare const modern: number;\n',
    'near.ts': 'export const near = 1;\n',
    'directory/index.ts': 'export const near = 1;\n',
    'child.ts': `import { Component, Input } from '@angular/core';
@Component({ selector: 'app-child', template: '' }) export class Child { @Input() a = ''; }
`,
    'main.ts': `import { Component } from '@angular/core';
import { Child } from './child';
@Component({ selector: 'app-main', imports: [Child], template: '<app-child [a]="1" />' })
export class Main { later = () => import('./child').then((file) => file.Child); }
`,
  }
  for (const extension of ['ts', 'mts', 'cts']) {
    files[`uses.${extension}`] = `import { from } from 'dual';
import { modern } from 'modern';
import { near } from './near';
import { near as inDirectory } from './directory';
import { gone } from './gone';
import required = require('dual');
import type { from as ofImport } from 'dual' with { 'resolution-mode': 'import' };
export const values: boolean[] = [from, near, inDirectory, required.from];
export const types: boolean = null! as typeof ofImport;
export const later = async () => { const found: boolean = (await import('dual')).from; };
`
  }
  const compilerOptions = { target: 'es2022', ...options }
  return { hasTypeScript: true, changes: [], options: { compilerOptions }, files }
}

/** Packages that have `null` for some imports. The type of `from` says which file it is from. */
const importsOfNull = (compilerOptions) => {
  const from = (name) => `export declare const from: { ${name}: 1 };\n`
  const [open, first, last] = ['./open.d.ts', './first.d.ts', './last.d.ts']
  const targets = {
    '.': { import: null, require: null, default: open },
    './after': { types: open, default: null },
    './before': { node: null, import: null, default: open },
    './closed': null,
    './closed/*': null,
    './*': './*.d.ts',
    './list': [null, open],
    './lists': [{ import: null, require: null }, [null], open],
    './nested': { types: { import: null, require: null, default: first }, default: last },
    './other': { browser: null, default: open },
    './pattern/*': { types: null, default: './*.d.ts' },
    './wrong': { types: false, default: ['nowhere', open] },
  }
  const names = ['', '/after', '/before', '/closed', '/closed/open', '/list', '/lists', '/nested']
  names.push('/open', '/other', '/pattern/open', '/wrong')
  const manifest = (name, more) => JSON.stringify({ name, version: '1.0.0', ...more })
  const files = {
    'package.json': manifest('nothing', { type: 'module' }),
    'app/package.json': manifest('app', {
      exports: { './own': { types: null, default: './values.ts' }, './none': null },
      imports: { '#own': [null, './values.ts'], '#none': null, '#typed': 'typed' },
    }),
    'app/values.ts': from('values').replace('declare const from:', 'const from =').replace(';', ''),
    // Those of `@types` and of the directory above have all that can be `null` in the package.
    'node_modules/above/package.json': manifest('above'),
  }
  for (const name of ['bare', 'typed', 'above']) {
    files[`app/node_modules/${name}/package.json`] = manifest(name, { exports: targets })
    for (const file of ['open', 'first', 'last']) {
      files[`app/node_modules/${name}/${file}.d.ts`] = from(file)
    }
  }
  files['app/node_modules/@types/typed/package.json'] = manifest('@types/typed')
  for (const name of names) {
    const file = `${name || '/index'}.d.ts`
    files[`app/node_modules/@types/typed${file}`] = from('types')
    files[`node_modules/above${file}`] = from('above')
  }
  const imported = ['bare', 'typed', 'above'].flatMap((name) => names.map((it) => name + it))
  imported.push('app/own', 'app/none', '#own', '#none', '#typed')
  files['app/main.ts'] = imported
    .map(
      (name, index) => `import { from as from${index} } from '${name}';
export const value${index}: 0 = from${index};
`,
    )
    .join('')
  return {
    hasTypeScript: true,
    changes: [],
    project: 'app/tsconfig.json',
    options: { compilerOptions },
    files,
  }
}

const main = (template, rest) => ({ 'main.ts': component(template, rest) })

const TWO_WAY = `
@Directive({ selector: '[value]' })
export class Value { @Input() value = 0; }
@Component({ selector: 'app-listener', template: '' })
export class Listener { @Output() valueChange = new EventEmitter<number>(); }
`

const REQUIRED = `
@Directive({ selector: '[needs]' })
export class Needs { @Input({ required: true }) needs!: number; @Input({ required: true }) also!: number; }
`

const TITLED = `@Directive({ selector: '[titled]' })
export class Titled {}`

const DEFERRED = `import { Later, LaterPipe } from './later';
`
const LATER = `import { Component, Pipe } from '@angular/core';
@Component({ selector: 'app-later', template: '' })
export class Later {}
@Pipe({ name: 'later' })
export class LaterPipe { transform(value: number) { return value; } }
`

/** Directives whose errors describe the values of expressions, except for those of strings. */
const values = (expressions, before = '') => ({
  'main.ts': [
    "import { Directive } from '@angular/core';",
    before,
    ...expressions.map(
      (value, index) => `@Directive({ selector: ${value} as any }) export class Of${index} {}`,
    ),
    '',
  ].join('\n'),
})

/** Turns extended diagnostics into errors, which ngc shows also if there are others. */
/** The text of the JSON file is an error if the program has it. */
const WITH_JSON = {
  'main.ts': 'export const main: string = 1;\n',
  'data/data.json': '{ "a": 1 "b": 2 }\n',
}

const EXTENDED = { angularCompilerOptions: { extendedDiagnostics: { defaultCategory: 'warning' } } }

module.exports = [
  // Which files `include` leads to.
  ...[
    ['node10', { moduleResolution: 'node' }],
    ['CommonJS', { module: 'commonjs', moduleResolution: undefined }],
    ['AMD', { module: 'amd', moduleResolution: undefined, ignoreDeprecations: '6.0' }],
    ['a bundler', {}],
    ['Node.js', { module: 'nodenext', moduleResolution: undefined }],
    ['Node.js 16', { module: 'node16', moduleResolution: undefined }],
  ].map(([name, compilerOptions]) => ({
    name: `JSON files with resolveJsonModule as it is for ${name}`,
    changes: [],
    hasTypeScript: true,
    options: { compilerOptions },
    roots: { include: ['*.ts', 'data/*.json'] },
    files: WITH_JSON,
  })),
  {
    name: 'nothing but JSON files',
    changes: [],
    options: { compilerOptions: { moduleResolution: 'node' } },
    roots: { include: ['data/*.json'] },
    files: WITH_JSON,
  },
  {
    name: 'a JSON file that the tsconfig has by its name',
    changes: [],
    options: { compilerOptions: { moduleResolution: 'node' } },
    roots: { files: ['lib.d.ts', 'main.ts', 'data/data.json'], include: ['data/*.json'] },
    files: WITH_JSON,
  },
  {
    name: 'options of TypeScript for these files among those of Angular',
    changes: ['FilesWithoutAngularOptions'],
    options: {
      compilerOptions: { allowJs: false },
      angularCompilerOptions: { allowJs: true, checkJs: true, resolveJsonModule: false },
    },
    roots: { include: ['*.ts', '*.js', 'data/*.json'] },
    files: { ...WITH_JSON, 'script.js': '/** @type {string} */\nexport const script = 1;\n' },
  },

  // Options.
  {
    name: 'strictTemplates is not set',
    changes: ['StrictTemplates'],
    options: { angularCompilerOptions: { strictTemplates: undefined } },
    files: main('<b value="1"></b>', { imports: 'Value', before: TWO_WAY }),
  },
  {
    name: 'fullTemplateTypeCheck',
    changes: ['NoFullTemplateTypeCheck'],
    options: { angularCompilerOptions: { strictTemplates: false, fullTemplateTypeCheck: true } },
    files: main('@if (true) { {{ missing }} } <b *ngIf="true">{{ also }}</b>', { imports: 'NgIf' }),
  },
  {
    name: 'strictTemplates without fullTemplateTypeCheck',
    changes: ['NoFullTemplateTypeCheck', 'NextDocumentation'],
    options: { angularCompilerOptions: { fullTemplateTypeCheck: false } },
    files: main('{{ missing }}'),
  },
  {
    name: 'neither strictTemplates nor fullTemplateTypeCheck',
    changes: [],
    options: { angularCompilerOptions: { strictTemplates: false, fullTemplateTypeCheck: false } },
    files: main('@if (true) { {{ missing }} } <b *ngIf="true">{{ also }}</b>', { imports: 'NgIf' }),
  },
  {
    name: 'options of TypeScript that are not set',
    changes: ['TypeScript6'],
    options: {
      compilerOptions: {
        target: undefined,
        module: undefined,
        moduleResolution: undefined,
        strict: undefined,
      },
    },
    files: main('<b *ngIf="true">{{ a.length }}</b>', {
      imports: 'NgIf',
      body: 'a: string | null = null; f(a) { return a; }',
    }),
  },
  {
    name: 'sources outside of the directory of the tsconfig',
    changes: ['TypeScript6'],
    project: 'app/tsconfig.json',
    options: { compilerOptions: { outDir: 'out' } },
    files: {
      'app/main.ts': `import { a } from '../shared/a';\nexport const b: string = a;\n`,
      'shared/a.ts': 'export const a = 1;\n',
    },
  },
  {
    name: 'the same with composite',
    changes: [],
    project: 'app/tsconfig.json',
    options: { compilerOptions: { outDir: 'out', composite: true } },
    files: {
      'app/main.ts': `import { a } from '../shared/a';\nexport const b: string = a;\n`,
      'shared/a.ts': 'export const a = 1;\n',
    },
  },
  {
    name: 'a package that imports its own outputs',
    changes: [],
    project: 'app/tsconfig.json',
    options: { compilerOptions: { outDir: 'dist' } },
    files: {
      'app/package.json': JSON.stringify({
        name: 'mine',
        type: 'module',
        exports: { '.': './dist/index.js', './deep': './dist/part.js' },
        imports: { '#part': './dist/src/part.js' },
      }),
      'app/index.ts': `export const index = 1;\n`,
      'app/src/part.ts': `export const part = 1;\n`,
      'app/main.ts': `import { index } from 'mine';
import { nothing } from 'mine/deep';
import { part } from '#part';
import { a } from '../shared/a';
export const all: string[] = [index, part, a];
`,
      'shared/a.ts': 'export const a = 1;\n',
    },
  },
  {
    name: 'a package that imports itself with node10',
    changes: [],
    hasTypeScript: true,
    options: { compilerOptions: { module: 'es2022', moduleResolution: 'node10' } },
    files: {
      'package.json': JSON.stringify({
        name: 'mine',
        exports: { '.': './index.ts', './deep': './deep.ts' },
      }),
      'index.ts': 'export const index = 1;\n',
      'deep.ts': 'export const deep = 1;\n',
      'main.ts': `import { index } from 'mine';
import { deep } from 'mine/deep';
import { a } from './node_modules/other';
import { b } from './node_modules/plain';
export const all: [string, string] = [a, b];
export const own = [index, deep];
`,
      'node_modules/other/package.json': JSON.stringify({
        name: 'other',
        exports: { '.': { types: './index.d.ts' }, './deep': { types: './deep.d.ts' } },
      }),
      'node_modules/other/index.d.ts': `export { deep as a } from 'other/deep';\n`,
      'node_modules/other/deep.d.ts': 'export declare const deep: number;\n',
      'node_modules/plain/index.d.ts': `export { c as b } from 'inner';\n`,
      'node_modules/inner/package.json': JSON.stringify({
        name: 'inner',
        types: './types.d.ts',
        exports: { '.': { types: './other.d.ts' } },
      }),
      'node_modules/inner/types.d.ts': 'export declare const c: number;\n',
      'node_modules/inner/other.d.ts': 'export declare const c: string;\n',
    },
  },
  // Only a reference with a mode follows the `exports` then.
  ...[
    ['node10', { moduleResolution: 'node10' }],
    ['a node10 that is ignored', { moduleResolution: 'node10', ignoreDeprecations: '6.0' }],
    ['classic', { moduleResolution: 'classic', ignoreDeprecations: '6.0' }],
    ['a bundler without exports', { resolvePackageJsonExports: false, customConditions: ['mine'] }],
  ].map(([name, compilerOptions]) => ({
    name: `references to types for import and for require with ${name}`,
    changes: [],
    hasTypeScript: true,
    options: { compilerOptions: { module: 'es2022', ...compilerOptions } },
    roots: { files: ['lib.d.ts', 'imports.ts', 'requires.ts', 'plain.ts'] },
    files: {
      'imports.ts': `/// <reference types="closed" resolution-mode="import" />
/// <reference types="closed/part" resolution-mode="import" />
/// <reference types="both" resolution-mode="import" />
/// <reference types="node-only" resolution-mode="import" />
/// <reference types="my-condition" resolution-mode="import" />
/// <reference types="plain/file" resolution-mode="import" />
export const all: string[] = [closed, part, bothImport, bothRequire, bothMain, nodeOnly, mine, plain];
`,
      'requires.ts': `/// <reference types="closed" resolution-mode="require" />
/// <reference types="both" resolution-mode="require" />
export {};
`,
      'plain.ts': `/// <reference types="both" />
/// <reference types="node-only" />
export {};
`,
      ...Object.fromEntries(
        Object.entries({
          closed: { './part': { types: './part.d.ts' } },
          both: { '.': { import: './import.d.ts', require: './require.d.ts' } },
          'node-only': { '.': { node: './node.d.ts' } },
          'my-condition': { '.': { mine: './mine.d.ts' } },
          plain: undefined,
        }).map(([name, exports]) => [
          `node_modules/${name}/package.json`,
          JSON.stringify({ name, version: '1.0.0', exports }),
        ]),
      ),
      'node_modules/closed/index.d.ts': 'declare const closed: number;\n',
      'node_modules/closed/part.d.ts': 'declare const part: number;\n',
      'node_modules/both/index.d.ts': 'declare const bothMain: number;\n',
      'node_modules/both/import.d.ts': 'declare const bothImport: number;\n',
      'node_modules/both/require.d.ts': 'declare const bothRequire: number;\n',
      'node_modules/node-only/node.d.ts': 'declare const nodeOnly: number;\n',
      'node_modules/my-condition/mine.d.ts': 'declare const mine: number;\n',
      'node_modules/plain/file.d.ts': 'declare const plain: number;\n',
    },
  })),
  {
    name: 'emitDeclarationOnly',
    changes: ['RejectsEmitDeclarationOnly'],
    options: { compilerOptions: { declaration: true, emitDeclarationOnly: true } },
    files: main(''),
  },
  {
    name: 'typeCheckHostBindings is not set',
    changes: ['HostBindingTypeCheckByDefault'],
    files: main('', { metadata: " host: { '[title]': 'missing' }," }),
  },
  {
    name: 'typeCheckHostBindings',
    changes: ['HostBindingTypeCheck'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: main('', { metadata: " host: { '[title]': 'missing', '(click)': 'also()' }," }),
  },
  {
    name: 'animations in host bindings',
    changes: ['AnimationsInHostBindings'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: main('', {
      metadata: " host: { '[animate.enter]': 'a', '(animate.leave)': 'b($event)' },",
      body: "a = ''; b(event: { c: number }) {}",
    }),
  },

  {
    name: 'options and values of a newer TypeScript',
    changes: [],
    hasTypeScript: true,
    options: {
      compilerOptions: {
        target: 'es2024',
        module: 'node18',
        moduleResolution: undefined,
        noUncheckedSideEffectImports: true,
        rewriteRelativeImportExtensions: true,
        erasableSyntaxOnly: true,
        stableTypeOrdering: true,
        deduplicatePackages: true,
      },
    },
    files: {},
  },

  ...[
    ['a bundler for CommonJS modules', { module: 'commonjs' }],
    ['no kind of modules', { module: 'none' }],
    [
      'JSON files with classic resolution',
      { moduleResolution: 'classic', resolveJsonModule: true },
    ],
    [
      'UMD modules like those of ES2015',
      {
        module: 'umd',
        moduleResolution: 'node10',
        verbatimModuleSyntax: true,
        resolveJsonModule: true,
      },
    ],
    [
      'no values for the options that take a word',
      {
        target: '',
        module: '',
        moduleResolution: '',
        lib: [''],
        jsx: '',
        newLine: '',
        moduleDetection: '',
      },
    ],
    ['an unknown jsx', { jsx: 'none' }],
    ['an unknown module resolution', { moduleResolution: 'webpack' }],
    ['names of removed options with other letters', { KeyOfStringsOnly: true, charSet: 'a' }],
    ['the removed option out', { out: 'main.js' }],
  ].map(([name, compilerOptions]) => ({
    name,
    changes: [],
    hasTypeScript: true,
    isPrinted: true,
    options: { compilerOptions },
    files: { 'main.ts': 'export const main: string = 1;\n' },
  })),
  {
    name: 'options of later versions in a file that is extended',
    changes: [],
    hasTypeScript: true,
    isPrinted: true,
    roots: { extends: './base.json', files: ['main.ts'] },
    files: {
      'base.json': `{
  "compilerOptions": {
    "libReplacement": true, "stableTypeOrdering": true,
    "module": "node20",
    "lib": ["es2023", "es2024", "es2025"]
  }
}`,
      'main.ts': 'export const main: string = 1;\n',
    },
  },
  {
    name: 'errors with other words in TypeScript 7',
    changes: [],
    hasTypeScript: true,
    options: {
      compilerOptions: { module: 'es2022', allowJs: true, checkJs: true },
    },
    roots: { include: ['*'] },
    files: {
      'globals.d.ts': `interface ImportAttributes {}
interface ImportCallOptions {}
interface ImportMeta {}
interface Promise<T> {}
declare var Promise: any;
`,
      'data.d.ts': 'export const data: number;\n',
      'main.ts': `import { data } from './data' with { type: 'data' };
export const later = import('./data', { with: { type: 'data' } });
export const constant = data as const;
export function main() { return class { all = arguments; }; }
label: class Labelled {}
`,
      'script.js': `/** @type {number} */\nexport function script() {}\n`,
    },
  },
  {
    name: 'errors with other words in TypeScript 7 about modules',
    changes: [],
    hasTypeScript: true,
    options: {
      compilerOptions: { module: 'commonjs', moduleResolution: 'node10', target: 'es2015' },
    },
    files: {
      'globals.d.ts': `interface AsyncDisposable {}
interface Disposable {}
interface ImportMeta {}
`,
      'main.ts': `export const meta = import.meta;
export class Object {}
declare const all: any;
await all;
for await (const one of all) { }
await using used = all;
`,
    },
  },
  {
    name: 'modules of ECMAScript in files of CommonJS',
    changes: [],
    hasTypeScript: true,
    options: {
      compilerOptions: {
        module: 'nodenext',
        moduleResolution: 'nodenext',
        verbatimModuleSyntax: true,
      },
    },
    files: {
      'package.json': '{ "type": "module" }',
      'other.cts': `export = 1;\n`,
      'main.cts': `import other from './other.cjs';\nexport { other };\nexport const a = 1;\n`,
      'near.ts': `export const near = 1;\n`,
      'old/package.json': '{ "type": "commonjs" }',
      'old/near.ts': `export const near = 1;\nexport { near as same };\n`,
    },
  },
  {
    name: 'imports of a project for Node.js',
    // Since TypeScript 5.8, a `require` can lead to a file of `"type": "module"`.
    ...importsWithModes('commonjs', { module: 'nodenext', moduleResolution: 'nodenext' }),
  },
  {
    name: 'imports of a project for Node.js 16',
    ...importsWithModes('module', { module: 'node16', moduleResolution: undefined }),
  },
  {
    name: 'imports that stay as they are',
    ...importsWithModes('module', { module: 'preserve' }),
  },
  { name: 'packages with null for a bundler', ...importsOfNull({}) },
  {
    name: 'packages with null for Node.js',
    ...importsOfNull({ module: 'nodenext', moduleResolution: 'nodenext' }),
  },
  {
    name: 'packages with escaped names',
    changes: [],
    hasTypeScript: true,
    files: {
      // JSON of Go or .NET.
      'node_modules/a/package.json': String.raw`{ "name": "a", "exports": {
  ".": { "types@\u003e=5.0": "./new.d.ts", "types": "./old.d.ts" },
  "./closed": { "types@\u003e=5.0": null, "types": "./old.d.ts" },
  "./older": { "types@\u003c5.0": "./new.d.ts", "types": "./old.d.ts" } } }`,
      'node_modules/b/package.json': String.raw`{ "name": "b", "types": "./old.d.ts",
  "\u0074ypesVersions": { "\u003e=5.0": { "*": ["new.d.ts"] } } }`,
      ...Object.fromEntries(
        ['a/new', 'a/old', 'b/new', 'b/old'].map((name) => [
          `node_modules/${name}.d.ts`,
          `export declare const from: '${name}';\n`,
        ]),
      ),
      'main.ts': ['a', 'a/closed', 'a/older', 'b']
        .map(
          (name, index) => `import { from as from${index} } from '${name}';
export const value${index}: 0 = from${index};
`,
        )
        .join(''),
    },
  },
  {
    name: 'packages with a tsconfig for each version',
    changes: [],
    hasTypeScript: true,
    roots: { extends: ['escaped', 'main'], files: ['lib.d.ts', 'main.ts'] },
    files: {
      'node_modules/escaped/package.json': String.raw`{ "exports": {
  "types@\u003c6.0": "./5.json", "default": "./6.json" } }`,
      'node_modules/escaped/5.json': '{ "compilerOptions": { "noUnusedLocals": true } }',
      'node_modules/escaped/6.json': '{ "compilerOptions": { "noUnusedParameters": true } }',
      'node_modules/main/package.json': '{ "tsconfig": "main.json" }',
      'node_modules/main/main.json': '{ "compilerOptions": { "noImplicitReturns": true } }',
      'main.ts': `const unused = 1;
export function is(parameter: 1): 1 | undefined { if (unused) return 1; }
function other() {}
`,
    },
  },
  {
    name: 'options of Angular in packages of which it does not find all',
    changes: [],
    hasTypeScript: true,
    roots: { extends: ['exports', 'field', 'index', 'main'], include: ['*.ts'] },
    files: {
      'node_modules/exports/package.json': '{ "exports": "./base.json" }',
      'node_modules/exports/base.json':
        '{ "angularCompilerOptions": { "strictNullInputTypes": false } }',
      'node_modules/field/package.json': '{ "tsconfig": "./base.json" }',
      'node_modules/field/base.json': '{ "angularCompilerOptions": { "strictInputTypes": false } }',
      'node_modules/index/tsconfig.json':
        '{ "angularCompilerOptions": { "strictOutputEventTypes": false } }',
      'node_modules/main/package.json': '{ "main": "./tsconfig.json" }',
      'node_modules/main/tsconfig.json':
        '{ "angularCompilerOptions": { "strictAttributeTypes": false } }',
      'main.ts': component('<input app-child b="1" [a]="null" [b]="\'2\'" (c)="d = $event" />', {
        imports: 'Child',
        before: `
@Directive({ selector: '[app-child]' })
export class Child { @Input() a = ''; @Input() b = 1; @Output() c = new EventEmitter<string>(); }
`,
        body: 'd = 1;',
      }),
    },
  },
  {
    name: 'packages with null for a tsconfig',
    changes: [],
    hasTypeScript: true,
    roots: { extends: ['base', 'base/list'], files: ['lib.d.ts', 'main.ts'] },
    files: {
      'node_modules/base/package.json': `{ "exports": {
  ".": { "require": null, "default": "./unused.json" },
  "./list": [null, "./parameters.json"] } }`,
      'node_modules/base/unused.json': '{ "compilerOptions": { "noUnusedLocals": true } }',
      'node_modules/base/parameters.json': '{ "compilerOptions": { "noUnusedParameters": true } }',
      'main.ts': `const unused = 1;\nexport function is(parameter: 1) {}\n`,
    },
  },
  {
    name: 'packages that are imported themselves',
    changes: [],
    hasTypeScript: true,
    isPrinted: true,
    options: { compilerOptions: { resolveJsonModule: true } },
    files: {
      'package.json': `{
  "dependencies": { "nullthrows": "1.1.1" },
  "imports": { "#env": { "production": "./prod.ts", "default": "./env.ts" } },
  "exports": { ".": { "types": "./index.d.ts", "default": "./index.js" }, "./*": ["./*.js"] }
}
`,
      'closed/package.json': `{ "exports": { "./*": { "import": "./*.js" }, "./internal/*": null } }
`,
      'versions/package.json': `{
  "exports": {
    "types@>=5.0": "./index.d.ts", "default": "./index.js"
  },
  "typesVersions": { ">=5.0": { "*": ["ts5/*"] }, "*": { "*": ["*"] } }
}
`,
      'main.ts': `import own from './package.json';
import closed from './closed/package.json';
import versions from './versions/package.json';
export const types: string = own.exports['.'].types;
export const env: 0 = own.imports['#env'];
export const list: 0 = own.exports['./*'];
export const internal: null = closed.exports['./internal/*'];
export const all: 0 = closed;
export const exports: typeof versions.exports = { 'types@>=5.0': 1, default: '' };
export const typesVersions: 0 = versions.typesVersions;
`,
    },
  },
  {
    name: 'a file of CommonJS next to modules that stay as they are',
    changes: [],
    hasTypeScript: true,
    options: { compilerOptions: { module: 'preserve' } },
    files: { 'main.cts': `export const a = 1;\nexport default a;\n` },
  },
  {
    name: 'files with components outside of the root directory',
    changes: [],
    options: { compilerOptions: { rootDir: 'src' } },
    files: {
      'src/main.ts': component('{{ missing }}', { before: "import '../shared/used';" }),
      'shared/alone.ts': component('{{ missing }}'),
      'shared/plain.ts': 'export const plain = 1;\n',
      'shared/used.ts': component('{{ missing }}'),
    },
  },
  {
    name: 'all types and one that is not there',
    changes: [],
    options: { compilerOptions: { types: ['*', 'missing'] } },
    hasTypeScript: true,
    files: { 'main.ts': 'export const a: string = 1;\n' },
  },
  {
    name: 'an import for the side effects of a file that is not there',
    changes: [],
    hasTypeScript: true,
    options: { compilerOptions: { noUncheckedSideEffectImports: true } },
    files: { 'main.ts': `import './nowhere';\nimport 'nowhere';\nexport {};\n` },
  },
  {
    name: 'wrong options with other words in TypeScript 7',
    changes: [],
    hasTypeScript: true,
    isPrinted: true,
    options: {
      compilerOptions: { allowImportingTsExtensions: true, paths: { '@app/*': ['app/*'] } },
    },
    files: { 'main.ts': 'export const main: string = 1;\n' },
  },
  {
    name: 'values without all properties of what is expected in a template',
    changes: [],
    files: {
      'main.ts': `import { Component, Directive, input, Input } from '@angular/core';
interface One { one: number }
interface Many { a: string; b: string; c: string; d: string; e: string; f: string }
@Directive({ selector: '[of]' })
export class Of<T extends One> { @Input() of!: T; needs = input.required<One>(); @Input() many!: Many; }
@Component({
  selector: 'app-main',
  imports: [Of],
  template: \`
    <p (keydown)="mouse($event)" (click)="one($event)" (input)="one({}); many({ a: '' })"></p>
    <p [of]="none" [needs]="none" [many]="none" (click)="one((none)); has.call(); has[has.name]()"></p>
    <p (click)="list(readonly); nested({ one: none }); two({ one: 1 }, none)"></p>
  \`,
})
export class Main {
  none = {};
  readonly: readonly number[] = [];
  has!: { name: 'call'; call(this: One): void };
  mouse(event: MouseEvent) {}
  one(value: One) {}
  many(value: Many) {}
  list(value: number[]) {}
  nested(value: { one: One }) {}
  two(...values: One[]) {}
}
`,
    },
  },

  {
    name: 'values without all properties of what is expected',
    changes: [],
    files: {
      'types.ts': `interface One { one: number }
interface Two { one: number; two: number }
declare const none: {};
declare const list: readonly number[];
declare function one(value: One | undefined, ...others: One[]): void;
declare function overloaded(value: One): void;
declare function overloaded(value: One, other: number): void;
declare function generic<T extends One>(value?: T): (value: T) => void;
declare function numbers<T extends number[]>(value: T): void;
declare function callback(value: { (): void; one: number }): void;
declare function tag(texts: TemplateStringsArray, value: One, other: Two): void;
declare const has: { call(this: One): void; self: { call(this: One): void } };
class Made { constructor(value: One) {} }
class More extends Made { constructor() { super({}); } }
type Constrained<T extends One = {}, U extends Two = One> = T | U;

one({});
one(none, none, { one: none });
one((none));
one?.(none /* here */);
one(...[none]);
new Made({});
new Made(none as {});
overloaded({});
overloaded({}, 1);
generic<{}>();
generic<{}>;
generic<Two>()(none as One);
numbers(list);
numbers<readonly number[]>([]);
callback(() => {});
callback(() => {
  return;
});
callback(function () {});
tag\`\${none}\${{ one: 1 }}\`;
has.call();
has.self.call();
has['call']();
(has).call();
const a: Constrained<{}> | import('./types').Exported<{}> | undefined = undefined;
const b = {} satisfies One;
const c = (none) satisfies Two;
const d = list satisfies number[];
const e: One = none;
const f: number[] = list;
const g = (): One => none;
const h = none as One;
class Kept implements One {}
class Shown extends (null! as new <T extends One>() => T)<{}> {}
export type Exported<T extends One> = T;
export { a, b, c, d, e, f, g, h, More, Kept, Shown };
`,
    },
  },

  {
    // The check file of `main.mts` is `main.mts`, so what checks a template does not know its classes.
    name: 'components in modules with the extensions of Node.js',
    changes: [],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: {
      'main.mts': `import { Component, Directive, Input } from '@angular/core';
import { Alone } from './alone.mjs';
import { Host } from './host.cjs';
export interface Data { text: string }
@Directive({ selector: '[own]' })
export class Own { @Input() own = 0; }
@Component({
  selector: 'app-main',
  imports: [Own, Alone, Host],
  template: '{{ missing }} {{ a b }}',
})
export class Main {}
@Component({
  selector: 'app-other',
  imports: [Own, Alone, Host],
  template: '{{ missing }}<b [own]="true"></b><b [alone]="true"></b><b [host]="true"></b><missing></missing>',
})
export class Other { @Input({ required: true }) data!: Data; }
`,
      'alone.mts': `import { Directive, Input } from '@angular/core';
@Directive({ selector: '[alone]' })
export class Alone { @Input() alone = 0; }
`,
      'host.cts': `import { Directive, Input } from '@angular/core';
@Directive({ selector: '[host]', host: { '[title]': 'missing' } })
export class Host { @Input() host = 0; }
`,
      'user.ts': `import { Component } from '@angular/core';
import { Alone } from './alone.mjs';
import { Host } from './host.cjs';
import { Data, Other, Own } from './main.mjs';
@Component({
  selector: 'app-user',
  imports: [Own, Alone, Host, Other],
  template: '{{ missing }}<b [own]="true"></b><b [alone]="true"></b><b [host]="true"></b><app-other /><app-other [data]="1" />',
})
export class User {}
`,
    },
  },
  {
    name: 'errors in a module with the extension of Node.js that has a component',
    changes: [],
    files: {
      'main.mts': `import { Component } from '@angular/core';
const wrong: number = 'a';
@Component({ selector: 'app-main', template: '' })
export class Main { also: number = 'a'; }
`,
      'user.ts': `import { Main } from './main.mjs';\nexport const user: string = new Main().also;\n`,
    },
  },

  // Type constructors that a check file cannot declare.
  {
    name: 'bounds of type parameters that their file does not export',
    changes: [],
    files: {
      'pick.d.ts': 'type Pick<T, K extends keyof T> = { [P in K]: T[P] };\n',
      'index.ts': `export * from './other';\nexport { default as Renamed, Mode } from './mode';\n`,
      'mode.ts': `import { Directive, EventEmitter, input, Input, Output } from '@angular/core';
interface Data { a: number }
type Modes = 'single' | 'multiple';
type Chosen<M extends Modes> = M extends 'single' ? string : string[];
@Directive({ selector: '[mode]' })
export class Mode<M extends Modes = 'single'> {
  mode = input.required<M>();
  @Output() chosen = new EventEmitter<Chosen<M>>();
}
@Directive({ selector: '[data]', exportAs: 'data' })
export default class Renamed<const T extends Data, U extends keyof T = keyof T> {
  @Input() data!: T;
  @Input('other-key') key!: U;
  private value = 1;
}
export const last: number = 1; // The end of the file`,
      'other.ts': `import { Directive, Input } from '@angular/core';
interface Data { b: string }
@Directive({ selector: '[other]', exportAs: 'other' })
export class Mode2<T extends Data> { @Input() other!: T; }
`,
      'main.ts': `import { Component, Directive, Input } from '@angular/core';
import { Mode, Mode2, Renamed } from './index';
interface Data { a: number }
@Directive({ selector: '[own]', exportAs: 'own' })
export class Own<T extends Data> { @Input() own!: T; private value = 1; }
@Component({
  selector: 'app-main',
  imports: [Own, Mode, Mode2, Renamed],
  template: \`
    <p mode="single" (chosen)="one($event); many($event)"></p>
    <p mode="multiple" (chosen)="one($event); many($event)"></p>
    <p mode="none"></p>
    <p [data]="{ a: 1, b: 2 }" #data="data" other-key="c"></p>{{ data.data.b + data.data.c }}
    <p [other]="{ b: '' }" #other="other"></p>{{ other.other.c }}
    <p [own]="{ a: 1, b: 2 }" #own="own"></p>{{ own.own.b }}{{ own.own.c }}
  \`,
})
export class Main { one(value: string) {} many(value: string[]) {} }
@Component({
  selector: 'app-not-exported',
  imports: [Own],
  template: '<p [own]="{ a: 1 }" #own="own"></p>{{ take(own) }}{{ own.own.c }}',
})
class NotExported { take(value: Own<Data>) {} }
@Component({
  selector: 'app-generic',
  imports: [Own],
  template: '<p [own]="value" #own="own"></p>{{ take(own) }}{{ own.own.c }}',
})
export class Generic<T extends Data> { value!: T; take(value: Own<T>) {} }
`,
    },
  },
  {
    name: 'modules with such directives as values',
    changes: [],
    files: {
      'pick.d.ts': `type Pick<T, K extends keyof T> = { [P in K]: T[P] };
declare const Promise: Function;
`,
      'select.ts': `import { Directive, input } from '@angular/core';
type Mode = 'single' | 'multiple';
@Directive({ selector: '[select]' })
export class Select<M extends Mode> { select = input.required<M>(); static own = 1; }
@Directive({ selector: '[default]' })
export default abstract class Default<M extends Mode> { default = input.required<M>(); }
`,
      'package.d.ts': `import * as i0 from '@angular/core';
interface Data { a: number }
export declare class Packaged<T extends Data> {
  packaged: T;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Packaged<any>, "[packaged]", never, { "packaged": { "alias": "packaged"; "required": false; }; }, {}, never, never, true, never>;
}
export {};
`,
      'both.ts': `export * from './package';\nexport * from './select';\n`,
      'types.ts': `import * as both from './both';
import * as declared from './package';
import * as select from './select';
type Each<T> = { [K in keyof T]: 0 };
export const all: Each<typeof select & typeof declared> = { Select: 0, default: 0, Packaged: 0 };
export const statics: Each<typeof select.Select> = { prototype: 0, own: 0 };
export const [one]: 'Select'[] = null! as (keyof typeof both & keyof typeof select)[];
export const lazy = import('./select').then((it) => {
  const each: Each<typeof it> = { Select: 0, default: 0 };
});
`,
      'main.ts': `import { Component } from '@angular/core';
import { Packaged } from './package';
import Default, { Select } from './select';
@Component({
  selector: 'app-main',
  imports: [Default, Packaged, Select],
  template: '<p select="a" default="b" [packaged]="{ a: true }"></p>',
})
export class Main {}
`,
    },
  },
  {
    name: 'modules with such directives of one name',
    changes: [],
    files: {
      'pick.d.ts': 'type Pick<T, K extends keyof T> = { [P in K]: T[P] };\n',
      'one/select.ts': `import { Directive, input } from '@angular/core';
type Mode = 'one';
@Directive({ selector: '[one]' })
export class Select<M extends Mode> { one = input.required<M>(); }
`,
      'two/select.ts': `import { Directive, input } from '@angular/core';
type Mode = 'two';
@Directive({ selector: '[two]' })
export class Select<M extends Mode> { two = input.required<M>(); }
`,
      'both.ts': `export * from './one/select';\nexport * from './two/select';\n`,
      'types.ts': `import * as one from './one/select';
export const name: keyof typeof one = 'a';
export const member: keyof typeof one.Select = 'b';
`,
      'main.ts': `import { Component } from '@angular/core';
import { Select as One } from './one/select';
import { Select as Two } from './two/select';
@Component({ selector: 'app-main', imports: [One, Two], template: '<p one="a" two="b"></p>' })
export class Main {}
`,
    },
  },
  {
    name: 'a class that no other file can name next to declarations for others',
    changes: [],
    files: {
      'other.ts': `export class Other { one = 1; }\n`,
      'named.ts': `import { Directive, Input } from '@angular/core';
@Directive({ selector: '[named]' })
export class Named { @Input() named!: string; }
`,
      'all.ts': `import { Named } from './named';\nexport const all = [Named];\n`,
      'first.ts': `declare global { type First = string }
import { Component } from '@angular/core';
import { all } from './all';
@Component({ selector: 'app-first', imports: [all], template: '<p [named]="1">{{ first.b }}</p>' })
class Main { first!: First; }
export const main = Main;
`,
      'main.ts': `import { Component } from '@angular/core';
import { Other } from './other';
interface Hidden { a: number }
declare global {
  type GlobalAlias = string;
  const globalConst: number;
  class GlobalClass { private a; b: GlobalAlias; }
  enum GlobalEnum { A }
  namespace GlobalNamespace { const a: 1; type T = 2; }
}
declare module './other' {
  interface Other { two: string }
  type OtherAlias = string;
  const otherConst: number;
}
namespace Own { export const a = 1; }
@Component({
  selector: 'app-main',
  template: '{{ data.b }}{{ global.b.b }}{{ other.two.b }}{{ own.b }}',
})
export class Main<T extends Hidden> { data!: T; global!: GlobalClass; other!: Other; own = Own; }
`,
    },
  },
  {
    name: 'directives of classes that no file can name',
    changes: [],
    files: {
      'pick.d.ts': 'type Pick<T, K extends keyof T> = { [P in K]: T[P] };\n',
      'main.ts': `import { Component, Directive, EventEmitter, input, Output } from '@angular/core';
type Modes = 'single' | 'multiple';
export namespace Space {
  @Directive({ selector: '[mode]' })
  export class Mode<M extends Modes> {
    mode = input.required<M>();
    @Output() chosen = new EventEmitter<M extends 'single' ? string : string[]>();
  }
  @Component({
    selector: 'app-main',
    imports: [Mode],
    template: '<p mode="single" (chosen)="one($event)"></p><p mode="a" (chosen)="missing"></p>',
  })
  export class Main { one(value: string) {} }
}
`,
    },
  },
  {
    name: 'modules of Node.js',
    changes: [],
    options: { compilerOptions: { module: 'nodenext', moduleResolution: 'nodenext' } },
    files: {
      'package.json': '{ "type": "module" }',
      'pick.d.ts': 'type Pick<T, K extends keyof T> = { [P in K]: T[P] };\n',
      'types.ts': 'export interface Data { a: number }\n',
      'lib/generic.ts': `import { Directive, Input } from '@angular/core';
import { Data } from '../types.js';
@Directive({ selector: '[generic]', exportAs: 'generic' })
export class Generic<T extends Data> { @Input() generic!: T; }
`,
      'alone.mts': `import { Directive, Input } from '@angular/core';
@Directive({ selector: '[alone]' })
export class Alone { @Input() alone = 0; }
`,
      'main.ts': `import { Component } from '@angular/core';
import { Alone } from './alone.mjs';
import { Generic } from './lib/generic.js';
@Component({
  selector: 'app-main',
  imports: [Alone, Generic],
  template: \`
    <p [alone]="true"></p>
    <p [generic]="{ a: 1, b: 2 }" #a="generic"></p>{{ a.generic.b }}{{ a.generic.c }}
    <p [generic]="{ a: true }"></p>{{ missing }}
  \`,
})
export class Main {}
`,
    },
  },

  {
    name: 'modules with export =',
    changes: ['TypeScript6'],
    files: {
      'node_modules/zip/index.d.ts': `interface Zip { load(file: string): Zip; a: number }
declare var Zip: { new (): Zip };
export = Zip;
`,
      'node_modules/run/index.d.ts': `declare function run(a: (b: number) => void): string;
export = run;
`,
      'main.ts': `import * as Zip from 'zip';
import * as run from 'run';
run((a) => a.missing);
export const load = () => new Zip().load('a').missing;
`,
    },
  },

  // Options that leave something out.
  {
    name: 'classes that are not exported, with compileNonExportedClasses: false',
    changes: ['StandaloneClassesAreExported'],
    options: { angularCompilerOptions: { compileNonExportedClasses: false } },
    files: {
      'main.ts': `import { Component, NgModule, Directive, Input, Pipe } from '@angular/core';
class NoClass { @Input() a = 1; }
@Directive({ selector: '[dir]', standalone: false }) class Dir {}
@Pipe({ name: 'pipe', standalone: false }) class APipe { transform(a: string) { return a; } }
@Pipe({ name: 'alone' }) class Alone { transform(a: string) { return a; } }
@Component({ selector: 'c-c', template: '{{ nope }}' }) class C { @Input() c!: string; }
@Component({ selector: 'd-d', template: '{{ nope }}', standalone: false, imports: [C] }) class D {}
@Component({ selector: 'e-e', template: '{{ nope }}', standalone: false }) class E {}
@Component({ selector: 'f-f', template: '{{ nope }}<c-c [c]="1" />', standalone: false }) class F {}
@Component({ selector: 'g-g', template: '{{ nope }}', standalone: false }) export class G {}
@NgModule({ declarations: [F, G, APipe] }) export class M {}
@NgModule({ declarations: [G, APipe, M] }) class M2 {}
@Component({ selector: 'h-h', template: '{{ nope }}', imports: [C, Alone, E, M2] }) export class H {}
@Component({ selector: 'i-i', template: '<c-c [c]="1" />{{ 1 | alone }}', imports: [C, Alone] })
export class I {}
export { E as E2 };
`,
    },
  },
  {
    name: 'syntax of templates in local compilations',
    changes: [],
    options: { angularCompilerOptions: { compilationMode: 'experimental-local' } },
    files: {
      'main.ts': `import { Component, Directive } from '@angular/core';
import { Nope } from './nope';
@Component({ selector: 'a-a', imports: [Nope], template: '{{ 1 + }}' }) export class A {}
@Component({ selector: 'b-b', imports: Nope, template: '</b>{{ nope }}' }) export class B {}
@Component({ selector: 'c-c', hostDirectives: [Nope], template: '@for (a of b) {}' })
export class C {}
@Component({ selector: 'd-d', imports: [A, B], template: '<a-a [x]="1"/>{{ | }}' })
export class D {}
`,
    },
  },
  {
    name: 'local compilation',
    changes: [],
    options: { angularCompilerOptions: { compilationMode: 'experimental-local' } },
    files: {
      'other.ts': 'export const NAME = 1;\nexport const LIST: any = 1;\nexport class Other {}\n',
      'main.ts': `import { Component, NgModule, Directive, Pipe } from '@angular/core';
import { LIST, NAME, Other } from './other';
const wrong: number = 'a';
@Component({ selector: 'a-a', imports: [Other], template: '<p [title]="1">{{ nope }}</p>' })
export class A {}
@Component({ selector: 'b-b', hostDirectives: [Other], template: '{{ nope }}' })
export class B {}
@NgModule({ declarations: [A, B], imports: LIST, bootstrap: [A], schemas: LIST })
export class M {}
@Directive({ selector: '' }) export class D {}
@Pipe({ name: 1 }) export class P {}
@Component({ selector: 'e-e', template: '@defer (name a) {}', providers: [Other, D] }) export class E {}
@NgModule({ declarations: [D, P] }) export class N {}
@NgModule({ declarations: [D, P] }) export class O {}
@Component({ selector: 'c-c', template: '{{ a b }}' }) export class C {}
`,
    },
  },

  // Links and texts.
  {
    name: 'what is printed for errors in templates',
    changes: ['ListsOfRelatedInformation'],
    isPrinted: true,
    files: {
      ...main('{{ inline }}{{ a b }}<unknown />', {
        imports: 'External',
        before: "import { External } from './external';",
      }),
      'external.html': '{{ external }}\n',
      'external.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-external', templateUrl: './external.html' })
export class External {}
`,
    },
  },
  {
    name: 'missing pipes and directives',
    changes: ['PipeSuggestions', 'GuideLinks'],
    files: main(
      '{{ 1 | uppercase }} {{ 1 | missing }} <missing-element></missing-element> <b [missing]="1"></b> <b #a="missing"></b>',
    ),
  },
  {
    name: 'missing required inputs',
    changes: ['TagNamesOfMissingInputs'],
    files: main('<b title="a" needs="1"></b><ng-template needs></ng-template>', {
      imports: 'Needs',
      before: REQUIRED,
    }),
  },
  {
    name: 'split two-way binding',
    changes: ['DirectivesInTwoWayBindings', 'NextDocumentation'],
    files: main('<app-listener [(value)]="a"></app-listener>', {
      imports: 'Value, Listener',
      before: TWO_WAY,
      body: 'a = 1;',
    }),
  },
  {
    name: 'deferredImports outside of @defer',
    changes: ['DeferredImportsByBlock'],
    files: {
      'later.ts': LATER,
      ...main('<app-later /> <ng-template app-later /> {{ 1 | later }}', {
        before: DEFERRED,
        metadata: ' // @ts-ignore\n  deferredImports: [Later, LaterPipe],',
      }),
    },
  },
  {
    name: 'deferredImports of a block outside of it',
    changes: ['DeferredImportsByBlock'],
    files: {
      'later.ts': LATER,
      ...main(
        '<app-later /> <ng-template app-later /> {{ 1 | later }} @defer (name b) { <app-later /> }',
        {
          before: DEFERRED,
          metadata: ' // @ts-ignore\n  deferredImports: { a: [Later, LaterPipe], b: [LaterPipe] },',
        },
      ),
    },
  },
  {
    name: 'deferredImports whose import is needed',
    changes: [],
    files: {
      'later.ts': LATER,
      'main.ts': `import { Component } from '@angular/core';
import { Later } from './later';
@Component({
  selector: 'app-list',
  // @ts-ignore
  deferredImports: [Later],
  template: '@defer { <app-later /> }',
})
export class List { readonly later = Later; }
@Component({
  selector: 'app-blocks',
  // @ts-ignore
  deferredImports: { a: [Later] },
  template: '@defer (name a) { <app-later /> }',
})
export class Blocks {}
`,
    },
  },
  {
    name: 'deferredImports whose import is extended',
    changes: [],
    files: {
      'later.ts': LATER,
      ...main('@defer { <app-later /> }', {
        before: "import { Later } from './later'; class Sub extends Later {}",
        metadata: ' // @ts-ignore\n  deferredImports: [Later],',
      }),
      'blocks.ts': component('@defer (name a) { <app-later /> }', {
        before: "import { Later } from './later'; class Sub extends Later {}",
        metadata: ' // @ts-ignore\n  deferredImports: { a: [Later] },',
      }),
    },
  },
  {
    name: 'animations and animate.enter',
    changes: ['RejectsMixedAnimations'],
    files: main('<b animate.enter="a">{{ missing }}</b>', {
      metadata: ' // @ts-ignore\n  animations: [],',
    }),
  },
  {
    name: 'control flow and content projection',
    changes: ['ContentProjectionByAttribute', 'GuideOfContentProjection'],
    files: main('<app-box>@if (true) { <b title="a"></b><i></i> }</app-box>', {
      imports: 'Box',
      before: `@Component({ selector: 'app-box', template: '<ng-content select="b"/><ng-content/>' })
export class Box {}`,
    }),
  },
  {
    name: 'content projection of control flow with a declaration, and of boundaries',
    changes: ['LetsInContentProjection', 'BoundariesInContentProjection'],
    files: main(
      `<app-box>@if (true) { @let a = 1; <b></b> }</app-box>
<app-box>@boundary { <b></b><i></i> } @error { <b></b><i></i> }</app-box>`,
      {
        imports: 'Box',
        before: `@Component({ selector: 'app-box', template: '<ng-content select="b"/><ng-content/>' })
export class Box {}`,
      },
    ),
  },

  // Extended diagnostics.
  {
    name: 'extended diagnostics',
    changes: [
      'ExtendedDiagnosticLinks',
      'NoCodesInMessages',
      'SkipHydrationNotStatic',
      'UninvokedFunctionInTextInterpolation',
      'RemovesTemplateChecks',
      'NoFunctionInEventBinding',
      'NumericCssPropertyRequiresUnit',
    ],
    options: EXTENDED,
    files: main(
      `{{ s }} {{ f }} {{ text ?? 'b' }} {{ text?.length }} {{ o!['x'] }}
<b ([c])="n" (click)="f" (load)="g" ngSkipHydration="yes" attr.x="1" [style.width]="100"></b>
<b [ngSkipHydration]="true"></b> @let unused = 1;`,
      {
        imports: 'Banana',
        before:
          "@Directive({ selector: '[c]' })\nexport class Banana { @Input() c = 0; @Output() cChange = new EventEmitter<number>(); }",
        body: "s = signal(1); f() { return 1; } g = () => this.f(); text = 'a'; n = 1; o: { x: number } | null = { x: 1 };",
      },
    ),
  },
  {
    name: 'arrow functions in events',
    changes: [],
    files: main('<b (click)="() => f()"></b>', { body: 'f() { return 1; }' }),
  },
  {
    name: 'nullish coalescing without parentheses',
    changes: ['UnparenthesizedNullishCoalescing'],
    files: main('{{ a ?? b && c }}', { body: 'a: boolean | null = null; b = true; c = true;' }),
  },
  {
    name: 'track functions',
    changes: ['UninvokedTrackFunction', 'CallableTrackObjects', 'RemovesTemplateChecks'],
    files: main('@for (a of all; track f) { {{ a }} } @for (a of all; track call) { {{ a }} }', {
      body: 'all = [1]; f(index: number, item: number) { return item; } call!: { (): number };',
    }),
  },
  {
    name: 'structural directives',
    changes: ['MissingStructuralDirective'],
    files: main('<b *missing></b> <i *also="let a; from: 1"></i>'),
  },
  {
    name: 'structural directives with other directives',
    changes: ['MissingStructuralDirectiveByName'],
    files: main('<b *missing="1; from: 2"></b> <i *other></i>', {
      imports: 'From',
      before:
        "@Directive({ selector: '[missingFrom]' })\nexport class From { @Input() missingFrom = 0; }",
    }),
  },
  {
    name: 'defer triggers',
    changes: [
      'DeferTriggerMisconfiguration',
      'DeferTriggerOptions',
      'PrefetchWithoutMainTrigger',
      'IdlePrefetchTriggers',
      'PrefetchTriggerOptions',
      'PrefetchWhenExpressions',
    ],
    files: main(
      `@defer (on immediate; prefetch on idle) { a }
@defer (on timer(100ms); prefetch on timer(200ms)) { a }
@defer (on hover; prefetch on hover) { a } @placeholder { <b></b> }
@defer (on hover) { a }
@defer (prefetch on immediate) { a }
@defer (when a; prefetch when a) { a }
@defer (on idle; prefetch on idle) { a }
<b #t></b> @defer (on viewport(t); prefetch on viewport(t)) { a }
@defer (on immediate; on timer(1s)) { a }`,
      { body: 'a = true;' },
    ),
  },
  {
    name: 'options of triggers',
    changes: ['IdlePrefetchTriggers'],
    files: main(`@defer (on idle(100ms); prefetch on idle(200ms)) { a }
@defer (on idle(100ms); prefetch on idle(50ms)) { a }
@defer (on idle; prefetch on idle) { a }`),
  },
  {
    name: 'viewport options',
    changes: ['DeferTriggerOptions', 'PrefetchTriggerOptions'],
    files:
      main(`@defer (on viewport({ trigger: t, rootMargin: '1px' }); prefetch on viewport({ trigger: t, rootMargin: '2px' })) { a } <b #t></b>
@defer (on viewport({ rootMargin: '1px' })) { a } @defer (on viewport) { a }`),
  },
  {
    name: 'nullish checks in structural directives',
    changes: ['ChecksInStructuralAttributes'],
    options: EXTENDED,
    files: main('<b *ngIf="a ?? 1"></b> <b *ngIf="a?.toFixed()"></b>', {
      imports: 'NgIf',
      body: 'a = 1;',
    }),
  },
  {
    name: 'nullish checks after indexed accesses',
    changes: ['OptionalChainsOfIndexedAccess', 'NullishChecksFollowIndexedAccess'],
    options: EXTENDED,
    files: main('{{ a[0]?.b }} {{ a[0] ?? 1 }} {{ a[0].b?.toFixed() }} {{ a[0].b ?? 1 }}', {
      body: 'a: { b: number }[] = [];',
    }),
  },
  {
    name: 'signals that are not called',
    changes: [
      'NegatedSignals',
      'SignalsInControlFlow',
      'SignalsInNestedExpressions',
      'SignalAliases',
    ],
    options: EXTENDED,
    files: main(
      `<b [title]="!s"></b> @if (s) {} @else if (!s) {} @switch (s) { @case (1) {} }
<b [title]="a ? s : 'b'"></b> <b [title]="s!"></b> <b [title]="(s)"></b>
@let l = s; <b [title]="l"></b> {{ l }} @if (s; as v) { {{ v }} }`,
      { body: "s = signal('a'); a = true;" },
    ),
  },
  {
    name: 'names of functions at signals that are not called',
    changes: ['NamesOfOtherReceivers'],
    options: EXTENDED,
    files: main('{{ s.name }} {{ s!.name }} {{ l[0].set }} {{ o?.s!.length }} {{ s().name }}', {
      body: "s = signal('a'); l = [signal(1)]; o?: { s: import('@angular/core').WritableSignal<number> };",
    }),
  },
  {
    name: 'nullish checks after parentheses',
    changes: ['ParenthesizedExpressions'],
    options: EXTENDED,
    files: main('{{ (a)?.b }} {{ (a) ?? 1 }} {{ (a.b)?.toFixed() }}', { body: 'a = { b: 1 };' }),
  },
  {
    name: 'signals and inputs of the same name',
    changes: ['SignalsOfInputsWithSameName'],
    options: EXTENDED,
    files: main('<b title="a" [title]="s"></b> <i titled [title]="s"></i>', {
      imports: 'Titled',
      before: "@Directive({ selector: '[titled]' })\nexport class Titled { @Input() title: any; }",
      body: "s = signal('a');",
    }),
  },

  // Forms.
  {
    name: 'the first name of the directive for form fields',
    changes: ['SignalForms', 'FormFieldDirective', 'NoFieldDirective'],
    files: main('<input [field]="a" value="a"> <input [formField]="a">', {
      imports: 'Field, FormField',
      before: "import { Field, FieldTree, FormField } from '@angular/forms/signals';",
      body: 'a!: FieldTree<boolean>;',
    }),
  },
  {
    name: 'types of form fields',
    changes: ['NullInNumberInputs', 'NumbersInTextInputs'],
    files: main(
      `<input type="number" [formField]="a"> <input type="number" [formField]="b"> <input [formField]="a"> <input [formField]="c">
<input type="date" [formField]="c">`,
      {
        imports: 'FormField',
        before: "import { FieldTree, FormField } from '@angular/forms/signals';",
        body: 'a!: FieldTree<number>; b!: FieldTree<number | null>; c!: FieldTree<boolean>;',
      },
    ),
  },
  {
    name: 'limits of form fields for dates',
    changes: ['LimitsOfDateInputs'],
    files: main(
      `<input type="date" [formField]="a" [min]="1"> <input type="number" [formField]="b" [max]="2">
<input [type]="'time'" [formField]="a" min="3">`,
      {
        imports: 'FormField',
        before: "import { FieldTree, FormField } from '@angular/forms/signals';",
        body: 'a!: FieldTree<string>; b!: FieldTree<number>;',
      },
    ),
  },
  {
    name: 'bindings of form fields',
    changes: ['TwoWayBindingsOfFormFields', 'FormFieldGuide'],
    files: main('<input [formField]="a" [(value)]="b"> <input [formField]="a" value="a">', {
      imports: 'FormField',
      before: "import { FieldTree, FormField } from '@angular/forms/signals';",
      body: "a!: FieldTree<string>; b = 'a';",
    }),
  },

  // The schema of the DOM.
  {
    name: 'elements',
    changes: ['SearchElement', 'SelectedContentElement', 'GeolocationElement'],
    files: main('<search></search><selectedcontent></selectedcontent><geolocation></geolocation>'),
  },
  {
    name: 'properties',
    changes: [
      'AriaPropertyBindings',
      'AriaInvalidProperty',
      'AriaElementProperties',
      'PopoverProperties',
      'CredentiallessIframes',
      'LocalNamesOfTags',
    ],
    files: main(
      `<b [aria-label]="'a'" [ariaLabel]="'a'" [aria-invalid]="'a'" [ariaInvalid]="'a'"
[aria-owns]="a" [ariaOwnsElements]="a" [popover]="'a'"></b>
<button [popoverTargetElement]="a"></button><iframe [credentialless]="true"></iframe>
<svg><circle [missing]="1"></circle></svg>`,
      { body: 'a: any;' },
    ),
  },

  // Components and directives in templates.
  {
    name: 'two components for an element',
    changes: ['MultipleMatchingComponents'],
    files: main('<app-a></app-a>', {
      imports: 'A, B',
      before: `@Component({ selector: 'app-a', template: '' }) export class A {}
@Component({ selector: 'app-a', template: '' }) export class B {}`,
    }),
  },
  {
    name: 'directives that are not exported',
    changes: ['InlinesForUnexportedDirectives', 'NoPlacesOfUnexportedClasses'],
    files: main('<b value></b> <b [value]="missing"></b>', {
      imports: 'Value',
      before: "@Directive({ selector: '[value]' })\nclass Value { @Input() value: any; }",
    }),
  },
  {
    name: 'directives with bounds that are not exported',
    changes: ['NoPlacesOfUnexportedClasses', 'InlinesForUnexportedDirectives'],
    files: main('<b [value]="1"></b>', {
      imports: 'Value',
      before: `interface Bound { a: string }
@Directive({ selector: '[value]' })
class Value<T extends Bound> { @Input() value!: T; }`,
    }),
  },
  {
    name: 'directives with bounds that are not exported in a file with a component like that',
    changes: ['NoPlacesOfUnexportedClasses', 'InlinesForUnexportedDirectives'],
    files: main('<b [value]="1"></b>', {
      imports: 'Value',
      before: `interface Bound { a: string }
@Directive({ selector: '[value]' })
class Value<T extends Bound> { @Input() value!: T; }
@Component({ selector: 'app-other', imports: [Value], template: '<b [value]="1"></b>' })
class Other<T extends Bound> { @Input() other!: T; }`,
    }),
  },
  {
    name: 'host directives that are on an element more than once',
    changes: ['ConflictingHostDirectiveBindings'],
    files: main(
      '<b a b [d]="s" [e]="s"></b> <b a [host]="s" [d]="s"></b> <b a c [d]="s" (out)="f($event)"></b>',
      {
        imports: 'Host, A, B, C',
        before: `@Directive({ selector: '[host]' })
export class Host { @Input('host') value = 0; @Output() out = new EventEmitter<number>(); }
@Directive({ selector: '[a]', hostDirectives: [{ directive: Host, inputs: ['host: d'] }] })
export class A {}
@Directive({ selector: '[b]', hostDirectives: [{ directive: Host, inputs: ['host: e'] }] })
export class B {}
@Directive({ selector: '[c]', hostDirectives: [{ directive: Host, outputs: ['out'] }] })
export class C {}`,
        body: "s = 'a'; f(value: string) {}",
      },
    ),
  },
  {
    name: 'conflicting names of host directives',
    changes: ['ConflictingHostDirectiveBindings'],
    files: main('<b a b></b>', {
      imports: 'A, B',
      before: `@Directive() export class Host { @Input() c = 0; }
@Directive({ selector: '[a]', hostDirectives: [{ directive: Host, inputs: ['c: d'] }] })
export class A {}
@Directive({ selector: '[b]', hostDirectives: [{ directive: Host, inputs: ['c: e'] }] })
export class B {}`,
    }),
  },
  {
    name: 'strictUnclaimedEventNames',
    changes: ['UnclaimedEventNames'],
    options: { angularCompilerOptions: { strictUnclaimedEventNames: true } },
    files: main('<b titled (missingOne)="1" (missing)="1"></b>', {
      imports: 'Titled',
      before: TITLED,
    }),
  },
  {
    name: 'strictUnknownElements',
    changes: ['UnknownElementTypes'],
    options: { angularCompilerOptions: { strictUnknownElements: true } },
    files: main('<missing-element titled></missing-element>', {
      imports: 'Titled',
      before: TITLED,
    }),
  },
  {
    name: 'strictNgTemplateTypes',
    changes: ['NgTemplateTypes'],
    options: { angularCompilerOptions: { strictNgTemplateTypes: true } },
    files: main(
      '<ng-template [missing]="1"></ng-template><ng-template titled [other]="1" [titled]="1"></ng-template>',
      {
        imports: 'Titled',
        before: TITLED,
      },
    ),
  },

  // Blocks of host bindings and events.
  {
    name: 'listeners of own outputs',
    changes: ['HostListenersOfOwnOutputs'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: main('', {
      metadata: " host: { '(changed)': 'on($event)' },",
      body: '@Output() changed = new EventEmitter<string>(); on(value: number) {}',
    }),
  },
  {
    name: 'targets of void elements',
    changes: ['TargetsOfVoidElements'],
    files: main('<input (click)="$event.target.value" (load)="on($event.target)">', {
      body: 'on(value: number) {}',
    }),
  },
  {
    name: 'animations of host listeners',
    changes: ['AnimationsOfHostListeners'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: main('', { body: "@HostListener('animate.enter', ['$event']) on(value: number) {}" }),
  },
  {
    name: 'private members',
    changes: ['PrivateMembersInTemplates'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: main('{{ a }} {{ b }} <b value [value]="c"></b>', {
      imports: 'Value',
      before:
        "@Directive({ selector: '[value]' })\nexport class Value { @Input() private value = 0; }",
      metadata: " host: { '[title]': 'a' },",
      body: "private a = 'a'; protected b = 1; private c = 'c';",
    }),
  },

  // Blocks of templates.
  {
    name: 'bindings of elements and structural directives',
    changes: ['OnlyMicrosyntaxInputs'],
    files: main('<b *ngIf="true" [ngIf]="1" ngIfElse="a"></b> <b *value [value]="1" a="1"></b>', {
      imports: 'NgIf, Value',
      before:
        "@Directive({ selector: '[value]' })\nexport class Value { @Input() value = ''; @Input() a = 0; }",
    }),
  },
  {
    name: 'contexts of templates',
    changes: ['IgnoresTemplateContextGuards'],
    files: main('<b *dir="1; let a">{{ a }}</b>', {
      imports: 'Dir',
      before: `@Directive({ selector: '[dir]' })
export class Dir {
  @Input() dir = 0;
  static ngTemplateContextGuard(dir: string, ctx: any): ctx is {} { return true; }
}`,
    }),
  },
  {
    name: '@let declarations',
    changes: ['WholeLetDeclarations', 'GuideLinks'],
    files: main('@let a = 1; @let a = 2; <b #c></b> @let c = 3; <b value [(value)]="a"></b>', {
      imports: 'Value',
      before:
        "@Directive({ selector: '[value]' })\nexport class Value { @Input() value = 0; @Output() valueChange = new EventEmitter<number>(); }",
    }),
  },
  {
    name: 'external templates',
    changes: ['CategoriesOfExternalTemplates'],
    options: EXTENDED,
    files: {
      'main.html': '<b ([value])="a"></b>\n{{ missing }}\n',
      'main.ts': `import { Component, Directive, EventEmitter, Input, Output } from '@angular/core';
@Directive({ selector: '[value]' })
export class Value { @Input() value = 0; @Output() valueChange = new EventEmitter<number>(); }
@Component({ selector: 'app-main', imports: [Value], templateUrl: 'main.html' })
export class Main { a = 1; }
`,
    },
  },
  {
    name: 'conditions of defer triggers',
    changes: ['ConditionsOfDeferTriggers'],
    files: main('@defer (when f) { a }', { body: 'f() { return true; }' }),
  },
  {
    name: 'loops without track',
    changes: [],
    files: main('@for (a of missing) { {{ also }} }'),
  },
  {
    name: 'collections of loops',
    changes: ['WrappedLoopExpressions'],
    files: main('@for (a of b && c; track a) { {{ a }} } @for (a of d; track a) { {{ a }} }', {
      body: 'b: { e: number } | null = null; c = { e: 1 }; d: { e: number } = { e: 1 };',
    }),
  },

  // Expressions.
  {
    name: 'parentheses',
    changes: ['ParenthesizedExpressions'],
    files: main('{{ (s) }} <b [title]="(s)" (click)="(f)"></b>', { body: 's = signal(1); f() {}' }),
  },
  {
    name: 'writes',
    changes: ['AssignmentsAsBinary', 'WritesInWrittenValues', 'GuideLinks'],
    files: main(
      `<b (click)="a.b = 'c'; a['b'] = 'c'"></b> @let l = 1; <b (click)="l = 2"></b>
@for (x of [1]; track x) { <b (click)="x = 2; a.b = (x = 3)"></b> }`,
      { body: 'a = { b: 1 };' },
    ),
  },
  {
    name: 'object literals',
    changes: ['LiteralMapKeySpans'],
    files: main("<b [value]=\"{ a: 1, 'b': 2, c: 'd' }\"></b> {{ { a: missing } }}", {
      imports: 'Value',
      before:
        "@Directive({ selector: '[value]' })\nexport class Value { @Input() value!: { a: string }; }",
    }),
  },
  {
    name: 'safe navigation that is not needed',
    changes: ['SafeNavigationChains'],
    options: EXTENDED,
    files: main('{{ a?.b?.c.length }} {{ there?.b.toFixed() }}', {
      body: 'a?: { b?: { c: string } }; there = { b: 1 };',
    }),
  },
  {
    name: 'properties of events and namespaces of elements',
    changes: ['EventPropertyErrors', 'NamespacesOfTagNames'],
    files: main('<b [onclick]="1"></b> <other:b [title]="1"></other:b> <svg:other/>'),
  },
  {
    name: 'properties with a colon',
    changes: ['LocalNamesOfEventProperties'],
    files: main('<b [other:onclick]="1"></b> <b [other:title]="1"></b>'),
  },
  {
    name: 'safe navigation',
    changes: [
      'NativeSafeNavigation',
      'NativeSafeCalls',
      'SafeNavigationChains',
      'DeepSafeNavigationChains',
    ],
    files: main(
      `<b [value]="a?.b"></b> <b [value]="f?.()"></b> <b [value]="a?.b.c"></b> <b [value]="a?.b!.c.d"></b>
<b [value]="a?.['b']"></b> <b [value]="a?.b.f().c"></b> <b [value]="there?.b"></b> <b [value]="is?.()"></b>`,
      {
        imports: 'Value',
        before:
          "@Directive({ selector: '[value]' })\nexport class Value { @Input() value!: number; }",
        body: 'a?: { b: { c: { d: number }; f(): { c: number } } }; f?: () => number; there = { b: 1 }; is!: () => number;',
      },
    ),
  },
  {
    name: 'arrow functions',
    changes: ['ArrowFunctionParameterSpans'],
    files: main('{{ retry(attempt => attempt) }} {{ retry((attempt) => () => 1) }}', {
      body: 'retry(callback: () => number) {}',
    }),
  },

  {
    // A component each, as the parser of a template once repeated all errors before.
    name: 'syntax',
    changes: [],
    files: {
      'main.ts': `import { Component } from '@angular/core';
class A { a = 1; o = { a: 1 }; l = [1]; tag(a: TemplateStringsArray) { return 1; } }
${[
  '{{ typeof a }}',
  '{{ `a${a}` }}',
  "{{ 'a' in o }}",
  '{{ void a }}',
  '{{ a ** 2 }}',
  '{{ tag`a` }}',
  '{{ { ...o }.a }}',
  '{{ [...l].length }}',
  "{{ (/a/g).test('a') }}",
  '{{ a instanceof A }}',
  '{{ a = 1 }}',
  '<b (click)="a += 1"></b>',
  '<b (click)="a++"></b>',
  '{{ a }} // {{ a }}',
]
  .map((template, index) => {
    const text = template.replaceAll(/[`$]/g, '\\$&')
    return `@Component({ template: \`${text}\` }) export class Main${index} extends A {}\n`
  })
  .join('')}`,
    },
  },
  {
    name: 'entities',
    changes: [],
    files: main(
      '&#x110041; &#; {{ first }} <b title="&#1114112;">&x1; &half2; {{ second }}</b> &sup2; &frac12;',
    ),
  },
  {
    name: 'variables of loops',
    changes: [],
    files: main(
      `@for (a of [1]; track a; let b-c = $index) { {{ missing }} }
@for (a of [1]; track a; let a = $index) { {{ a.toFixed() }} }`,
    ),
  },
  {
    name: 'unknown variables of loops',
    changes: [],
    files: main('@for (a of [1]; track a; let b = $other, c = $index) { {{ b }} {{ c }} }'),
  },
  {
    name: 'parameters of loops',
    changes: ['SpellingOfLoopParameters'],
    files: main('@for (a of [1]; track a; track) {}'),
  },
  {
    name: 'syntax of blocks',
    changes: [],
    files: main(
      `@switch (a) { @case (1) @case (2) { a } @default never; }
@if (a) {} @else if (b; as c) { {{ c.d }} } @boundary { a } @error { b }`,
      { body: "a: 1 | 2 | 3 = 1; b = 'a';" },
    ),
  },

  // Classes.
  {
    name: 'inputs and outputs of the same name',
    changes: [],
    files: main('<b [a]="\'c\'"></b>', {
      imports: 'Two',
      before:
        "@Directive({ selector: '[a]' })\nexport class Two { @Input('a') b = 0; @Input('a') c = 0; }",
    }),
  },
  {
    name: 'what is no class in imports',
    changes: ['ElementsOfWrongImports', 'ElementsOfNestedImports'],
    files: {
      'main.ts': `import { Component } from '@angular/core';
declare const late: any;
@Component({ selector: 'app-a', template: '' }) export class A {}
@Component({ selector: 'app-one', template: '', imports: [A, 'b'] }) export class One {}
@Component({ selector: 'app-two', template: '', imports: [[A], [A, 'b'], 'c'] }) export class Two {}
@Component({ selector: 'app-late', template: '', imports: [A, late] }) export class Late {}
const LIST = [A, 'b'];
@Component({ selector: 'app-list', template: '', imports: LIST }) export class List {}
@Component({ selector: 'app-lists', template: '', imports: [LIST] }) export class Lists {}
`,
    },
  },
  {
    name: 'unused imports that a function or constant passes on',
    changes: [],
    files: {
      'chip.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-chip', template: '' }) export class Chip {}
@Component({ selector: 'app-other', template: '' }) export class Other {}
export function group(a: any) { return [a]; }
export const SHARED = [Chip];
`,
      'main.ts': `import { Component } from '@angular/core';
import * as chips from './chip';
import { Chip, Other, group, SHARED } from './chip';
const ONE = Chip; const LOCAL = [Chip]; export const EXPORTED = [Chip];
${[
  '[group(Chip)]',
  '[group(Chip), Other]',
  '[group(ONE), Other]',
  '[ONE, Other]',
  '[LOCAL, Other]',
  '[EXPORTED, Other]',
  '[SHARED, Other]',
  '[chips.Chip, Other]',
  '[[Chip].concat(Other)]',
  '[true ? Chip : Chip, Other]',
]
  .map(
    (imports, index) =>
      `@Component({ template: '<app-other/>', imports: ${imports} }) export class Main${index} {}\n`,
  )
  .join('')}`,
    },
  },
  {
    name: 'cycles and collisions of the imports and exports of a library',
    changes: [],
    options: {
      angularCompilerOptions: { compilationMode: 'partial', generateDeepReexports: true },
    },
    files: {
      'a.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-a', template: '<app-b/>{{ missing }}', standalone: false }) export class A {}
@Component({ selector: 'app-c', template: '@defer { <app-b/> }{{ missing }}', standalone: false }) export class C {}
@Component({ selector: 'app-d', template: '<b two></b>{{ 1 | two }}', standalone: false }) export class D {}
`,
      'b.ts': `import { Component } from '@angular/core';
import { A } from './a';
@Component({ selector: 'app-b', template: '<app-a/>', standalone: false }) export class B { a = A; }
`,
      'one.ts': `import { Directive } from '@angular/core';
@Directive({ selector: '[one]', standalone: false }) export class Dir {}
`,
      'two.ts': `import { Directive, Pipe } from '@angular/core';
import type { A } from './a';
import './side';
@Directive({ selector: '[two]', standalone: false }) export class Dir { a!: A; }
@Pipe({ name: 'two', standalone: false }) export class Two { transform(value: number) { return value; } }
`,
      'side.ts': `export * from './b';
`,
      'main.ts': `import { NgModule } from '@angular/core';
import { A, C, D } from './a';
import { B } from './b';
import * as one from './one';
import * as two from './two';
@NgModule({ declarations: [A, B, C, D, one.Dir, two.Dir, two.Two], exports: [one.Dir, two.Dir] }) export class Main {}
@NgModule({ imports: [Main], exports: [Main] }) export class Again {}
`,
    },
  },
  {
    // What ngtsc finds depends on the order in which it asks (`CycleResults.wouldBeCyclic`).
    name: 'cycles of imports that a library has already',
    changes: [],
    options: { angularCompilerOptions: { compilationMode: 'partial' } },
    files: {
      'a.ts': `import { Directive } from '@angular/core';
import { B } from './b';
import { Main } from './main';
@Directive({ selector: '[a]', standalone: false }) export class A { b = B; main = Main; }
`,
      'b.ts': `import { Directive } from '@angular/core';
import { A } from './a';
@Directive({ selector: '[b]', standalone: false }) export class B { a = () => A; }
`,
      'pipe.ts': `import { Pipe } from '@angular/core';
import { B } from './b';
@Pipe({ name: 'c', standalone: false }) export class C { b = B; transform(value: number) { return value; } }
`,
      'main.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-main', template: '<p a b></p>{{ 1 | c }}', standalone: false }) export class Main {}
@Component({ selector: 'app-only-b', template: '<p b></p>', standalone: false }) export class OnlyB {}
@Component({ selector: 'app-only-a', template: '<p a></p>', standalone: false }) export class OnlyA {}
`,
      // The program has this one before `list.ts` and the next one after it. By then the output of
      // `list.ts` has an import of `item.ts`.
      'before.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-before', template: '<app-list/>', standalone: false }) export class Before {}
`,
      'after.ts': `import { Component } from '@angular/core';
import './list';
@Component({ selector: 'app-after', template: '<app-list/>', standalone: false }) export class After {}
`,
      'list.ts': `import { Component } from '@angular/core';
import { ITEMS } from './items';
@Component({ selector: 'app-list', template: '<app-item/>', imports: [ITEMS], standalone: true }) export class List {}
`,
      'items.ts': `import { Item } from './item';
export const ITEMS = [Item] as const;
`,
      'item.ts': `import { Component } from '@angular/core';
import './before';
import './after';
@Component({ selector: 'app-item', template: '', standalone: true }) export class Item {}
`,
      'module.ts': `import { NgModule } from '@angular/core';
import { A } from './a';
import { After } from './after';
import { B } from './b';
import { Before } from './before';
import { List } from './list';
import { Main, OnlyA, OnlyB } from './main';
import { C } from './pipe';
@NgModule({ declarations: [C, A, B, Main, OnlyB, OnlyA, Before, After], imports: [List] }) export class Module {}
`,
    },
  },
  {
    name: 'imports that are part of a cycle and others',
    changes: [],
    options: { angularCompilerOptions: { compilationMode: 'partial' } },
    files: (() => {
      const imports = {
        typeOnly: `import type { Main } from './main';`,
        typeOnlyName: `import { type Main } from './main';`,
        typeOnlyNameAfterDefault: `import main, { type Main } from './main';`,
        noName: `import {} from './main';`,
        noNameAfterDefault: `import main, {} from './main';`,
        onlyDefault: `import main from './main';`,
        sideEffects: `import './main';`,
        exportedType: `export type { Main } from './main';`,
        exportedTypeOnlyName: `export { type Main } from './main';`,
        exportedTypes: `export type * from './main';`,
        exportedNothing: `export {} from './main';`,
        typeFirst: `import type { Two } from './two';\nimport './one';\nimport './two';`,
      }
      const names = Object.keys(imports)
      const files = names.map((name) => [
        `${name}.ts`,
        `import { Directive } from '@angular/core';
${imports[name]}
@Directive({ selector: '[${name}]', standalone: false }) export class ${name} {}
`,
      ])
      return {
        'main.ts': `import { Component } from '@angular/core';
@Component({ selector: 'app-main', template: '<p ${names.join(' ')}></p>', standalone: false }) export class Main {}
export default 1;
`,
        ...Object.fromEntries(files),
        'one.ts': `import './main';\n`,
        'two.ts': `import './main';\nexport interface Two {}\n`,
        'module.ts': `import { NgModule } from '@angular/core';
import { Main } from './main';
${names.map((name) => `import { ${name} } from './${name}';`).join('\n')}
@NgModule({ declarations: [Main, ${names.join(', ')}] }) export class Module {}
`,
      }
    })(),
  },
  {
    name: 'control flow directives next to other directives',
    changes: ['DirectivesOfTemplates'],
    options: EXTENDED,
    files: main(
      '<b *ngIf="1" [value]="1"></b> <b *ngIf="1" value></b> <b *ngFor="1" title="a"></b> <b *ngIf="1"></b>',
      {
        imports: 'Value',
        before: TWO_WAY,
      },
    ),
  },
  {
    name: 'missing directives next to other directives of the element',
    changes: ['DirectivesOfTemplates', 'DirectivesOfSymbols', 'MissingStructuralDirectiveByName'],
    options: EXTENDED,
    files: main(
      `<p *each></p>
<p *each input="a"></p>
<p *each [input]="'a'"></p>
<p *each generic></p>
<p *each (output)="$event"></p>
<p *each output></p>
<p *each plain></p>
<p *each plain #x></p>
<p *each plain #x="plain"></p>
<p *each plain #x="plain">{{ x }}</p>
<p *each each="a"></p>
<b *each each="a"></b>
<p *each host="a"></p>
<p *each outer="a"></p>
<p *each hidden></p>
<p *each hidden alias="a"></p>
<p *plain></p>
<p *plain="1"></p>
<p *input="'a'"></p>
<p *each="let x of []; index as i" input="a"></p>
<p *each><b input="a"></b></p>
<ng-template *each input="a"></ng-template>
<ng-container *each input="a"></ng-container>
<b *each></b>
<i-i *each></i-i>
<i-i *each #x></i-i>
<i-i *each #x>{{ x }}</i-i>
<i-i *each value="1"></i-i>
<p *ngIf="1" input="a"></p>
<p *ngIf="1" generic></p>
<p *ngIf="1" plain></p>
<p *ngIf="1" plain #x="plain"></p>
<p *ngIf="1" plain #x="plain">{{ x }}</p>
<p *ngIf="1" hidden></p>
<p *ngIf="1" each="b"></p>
<i-i *ngIf="1"></i-i>
<i-i *ngIf="1" value="1"></i-i>`,
      {
        imports: 'Plain, In, Generic, Out, Each, Host, Outer, Hidden, Item',
        before: `@Directive({ selector: '[plain]', exportAs: 'plain' }) export class Plain {}
@Directive({ selector: '[input]' }) export class In { @Input() input = ''; }
@Directive({ selector: '[generic]' }) export class Generic<T> { @Input() generic!: T; }
@Directive({ selector: '[output]' })
export class Out { @Output() output = new EventEmitter<number>(); }
@Directive({ selector: 'p[each]' }) export class Each { @Input() each = ''; }
@Directive({ selector: '[each]' }) export class Hosted {}
@Directive({ selector: '[host]', hostDirectives: [Hosted] })
export class Host { @Input() host = ''; }
@Directive({ selector: '[outer]', hostDirectives: [Host] })
export class Outer { @Input() outer = ''; }
@Directive({ selector: '[hidden]', hostDirectives: [{ directive: In, inputs: ['input: alias'] }] })
export class Hidden {}
@Component({ selector: 'i-i', template: '' }) export class Item { @Input() value = ''; }`,
      },
    ),
  },
  {
    name: 'classes that are not at the top level',
    changes: ['LinesOfInlineBlocks'],
    files: {
      'main.ts': `import { Component } from '@angular/core';
namespace N { @Component({ template: '{{ missing }}' }) export class One {} }
function make() {
  @Component({ template: '{{ missing }}' })
  class Two {}
  @Component({ template: '{{ missing }}' })
  class Three {} // Not in a line of its own.
  return [Two, Three];
}
@Component({ template: '{{ missing }}' }) class Four {} export { Four };
`,
    },
  },
  {
    name: 'extended diagnostics of classes that are not at the top level',
    changes: ['NestedBlocks'],
    files: {
      'main.ts': `import { Component } from '@angular/core';
function make() {
  @Component({ template: '{{ a ?? 2 }} <b *ngIf="a"></b> <b ([b])="a"></b> <b *missing></b>' })
  class One { a = 1; }
  return One;
}
namespace N {
  @Component({ template: '{{ a?.toFixed() }} @let unused = 1;' })
  export class Two { a = 1; }
}
@Component({ template: '{{ a ?? 2 }} <b *ngIf="a"></b>' })
class Three { a = 1; }
`,
    },
  },
  {
    name: 'nothing or a brace right after classes',
    changes: ['InlineBlocksRightAfterClasses'],
    files: {
      'main.ts': `import { Component } from '@angular/core';
@Component({ template: '{{ missing }}' }) class One {}
@Component({ template: '{{ missing }}' }) class Two {}`,
      'bounds.ts': `import { Component } from '@angular/core';
import { Needs } from './needs';
interface Bound { a: number }
@Component({ imports: [Needs], template: '<b [needs]="missing"></b>' })
export class Three<T extends Bound> {}`,
      'needs.ts': `import { Directive, input } from '@angular/core';
@Directive({ selector: '[needs]' })
export class Needs { needs = input(''); }
`,
      'unchecked.ts': `// @ts-nocheck
import { Component } from '@angular/core';
@Component({ template: '{{ missing }}' }) class Four {}`,
      'nested.ts': `import { Component } from '@angular/core';
namespace N { @Component({ template: '{{ missing }}' }) export class Five {}}`,
    },
  },
  {
    name: 'the member of a host binding is private',
    changes: ['NamesOfHostBindingDecorators'],
    options: { angularCompilerOptions: { typeCheckHostBindings: true } },
    files: {
      'main.ts': `import { Directive, HostBinding } from '@angular/core';
@Directive({ selector: '[one]' }) export class One { @HostBinding('title') private name = 'a'; }
@Directive({ selector: '[two]' }) export class Two { @HostBinding() private title = 'a'; }
`,
    },
  },
  {
    name: 'escapes in host bindings',
    changes: ['EscapesInHostBindings'],
    files: main('', { metadata: ` host: { '[title]': '\\'a\\' + missing' },` }),
  },
  {
    name: 'names of the file and the globals',
    changes: ['SymbolsToExpose'],
    files: {
      ...main(
        '{{ PREFIX }} {{ Exported }} {{ make() }} {{ String }} {{ console }} {{ Shape }} {{ Type }} {{ tools.x }} {{ Later }} {{ missing }}',
        {
          before:
            "import * as tools from './tools'; import { make, Type } from './tools';\n" +
            "import type { Later } from './tools';\n" +
            "const PREFIX = 'a'; export const Exported = 1; interface Shape {}",
        },
      ),
      'tools.ts':
        'export function make() {}\nexport interface Type {}\nexport class Later {}\nexport const x = 1;',
    },
  },
  {
    name: 'unused imports that a function returns',
    changes: [],
    files: {
      'main.ts': `import { Component } from '@angular/core';
import { group, Later } from './later';
const GROUPS = [group(Later)];
@Component({ selector: 'app-a', template: '', imports: [group(Later)] }) export class A {}
@Component({ selector: 'app-b', template: '<app-a />', imports: [group(Later), A] }) export class B {}
@Component({ selector: 'app-c', template: '', imports: GROUPS }) export class C {}
@Component({ selector: 'app-d', template: '<app-a />', imports: [GROUPS, A] }) export class D {}
`,
      'later.ts': `${LATER}export function group(a: unknown) { return [a] as any; }`,
    },
  },
  {
    name: 'object literals',
    changes: ['ParenthesizedLiteralMaps', 'LiteralMapKeySpans'],
    files: main(
      `<b (click)="go({a: 2}); {a: missing}" [title]="{a: missing}">{{ go({}) }} {{ go(1, {a: 1}) }} {{ {a: 1} | p: {b: 2} }}</b>
@for (a of {b: 1}; track {c: missing}) {} @if ({a: 1}; as b) { {{ b.c }} }
<b [title]="$any({a: 1}).x + {a: 1}.y"></b>`,
      {
        imports: 'P',
        before: "@Pipe({ name: 'p' }) export class P { transform(a: { b: 1 }, b: number) {} }",
        body: 'go() {}',
      },
    ),
  },
  {
    name: 'operands with operators',
    changes: ['OperandsAsText'],
    files: main(
      `@for (v of a < s; track v) {} @for (v of 2 - a; track v) {}
<b *ngIf="n || s as v">{{ v.missing }}</b> <b *ngIf="a == s"></b>
@switch (none || x) { @case ('a') { <b (click)="x.missing"></b> } }`,
      {
        imports: 'NgIf',
        body: "a = 1; s = 's'; n: { b: 1 } | null = null; none = null; x: 'a' | 'b' = 'a';",
      },
    ),
  },
  {
    name: 'conditions with constants around listeners',
    changes: ['OperandsAsText'],
    files: main(
      `@if ({}) { <b (click)="0"></b> } @else if (a) { <b (click)="0"></b> }
@if ({}) {} @else if (a === 1) { <b (click)="0"></b> } @else if (a || b) { <b (click)="0"></b> }
@if ({}) {} @else if (n ?? a) { <b (click)="0"></b> }
@if (a) { @if ({}) { <b (click)="0"></b> } }
@if (a) { @if ({} && b) { <b (click)="0"></b> } }
@if (a) { @if ({}; as c) { <b (click)="c"></b> } }
@if ({} || a) { @if (b) { <b (click)="0"></b> } }
@if ({}) { @switch (a) { @case (1) { <b (click)="0"></b> } } }
@if ({}) { @switch (a) { @case (1) {} @case (2) {} @default { <b (click)="0"></b> } } }
@switch ({} && a) { @case ({} && 1) { <b (click)="0"></b> } @default { <b (click)="0"></b> } }
@switch (a === 1) { @case (a === 2) { <b (click)="0"></b> } @default { <b (click)="0"></b> } }
<b *ngIf="{}"><i *ngIf="a" (click)="0"></i></b>
<b *ngIf="a"><i *ngIf="a || {}" (click)="0"></i></b>
<b *ngIf="{} || a"><i *ngIf="a" (click)="0"></i></b>`,
      { imports: 'NgIf', body: 'a = 1; b = 2; n: number | null = null;' },
    ),
  },
  {
    name: 'an error at a later use of a variable',
    changes: ['OperandsAsText'],
    files: main(
      `@for (v of a; track v; let i = $index) { <b (click)="n = i"></b> <i (click)="on(i)"></i> }
@for (v of a; track v; let i = $index) { <b (click)="n = 2 + i"></b> {{ on(i) }} }
<b *ngFor="let v of a; index as i" (click)="n = i">{{ on(i) }}</b>`,
      { imports: 'NgForOf', body: 'a = [1]; n = 0; on(value: string) {}' },
    ),
  },
  {
    name: 'places of casts',
    changes: ['PlacesInCasts'],
    options: {
      angularCompilerOptions: {
        strictSafeNavigationTypes: false,
        ...EXTENDED.angularCompilerOptions,
      },
    },
    files: main('{{ a?.[0] }} {{ s()?.toFixed() }}', { body: 'a = [1]; s = signal(1);' }),
  },
  {
    name: 'templates in namespaces',
    changes: ['NgTemplatesInNamespaces'],
    options: EXTENDED,
    files: main('<svg><ng-template needs [also]="s"></ng-template></svg>', {
      imports: 'Needs',
      before: REQUIRED,
      body: 's = signal(1);',
    }),
  },
  {
    name: 'components of other frameworks',
    changes: ['ForeignComponents'],
    files: main('<Button (a)="1"></Button>', {
      before:
        'declare const Button: unique symbol; declare const foreign: (component: unknown) => unknown;',
      metadata: '\n  // @ts-ignore\n  foreignImports: [foreign(Button)],',
    }),
  },
  {
    name: 'classes under strictStandalone',
    changes: [],
    options: { angularCompilerOptions: { strictStandalone: true } },
    files: {
      'main.ts': `import { Component, NgModule, Pipe } from '@angular/core';
@Component({ selector: 'app-a', template: '{{ missing }}', standalone: false }) export class A {}
@Pipe({ name: 'p', standalone: false }) export class P { transform() {} }
@NgModule({ declarations: [A, P], exports: [A, P] }) export class M {}
`,
    },
  },
  {
    name: 'type parameters without strictContextGenerics',
    changes: ['CopiesTypeParameters'],
    options: { angularCompilerOptions: { strictContextGenerics: false } },
    files: {
      'main.ts': component('<b [of]="1"></b>', {
        imports: 'Generic',
        before: "import { Generic } from './generic';",
      }),
      'generic.ts': `import { Directive, Input } from '@angular/core';
export type Bound = { a: number };
@Directive({ selector: '[of]' })
export class Generic<T extends Bound = Bound> { @Input() of!: T & Bound; }
`,
    },
  },
  {
    name: 'modifiers in the wrong order in a declaration file',
    changes: [],
    options: { compilerOptions: { skipLibCheck: true } },
    files: {
      'main.ts': component('<wrong-order [a]="s"></wrong-order>', {
        imports: 'WrongModule',
        before: "import { WrongModule } from './wrong';",
        body: "s = 's';",
      }),
      'wrong.d.ts': `import * as i0 from '@angular/core';
declare export class Wrong {
  a: number;
  static ɵcmp: i0.ɵɵComponentDeclaration<Wrong, "wrong-order", never, { "a": { "alias": "a"; "required": false; }; }, {}, never, never, true, never>;
}
declare export class WrongModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<WrongModule, never, [typeof Wrong], [typeof Wrong]>;
}
`,
    },
  },
  {
    name: 'files that are not there',
    changes: ['ComponentsWithoutTemplate'],
    files: {
      'main.ts': `import { Component } from '@angular/core';
declare const missing: any;
@Component({ selector: 'app-a', templateUrl: './a.html', styleUrls: ['./a.css'], imports: [missing] })
export class A {}
@Component({ selector: 'app-b', template: '{{ missing }}', styleUrls: ['./b.css'] }) export class B {}
`,
    },
  },
  {
    name: 'aliases that are no names',
    changes: [],
    files: main('@if (a; as b.c) { {{ b.c }} }', { body: 'a = 1; b = { c: 1 };' }),
  },
  {
    name: 'constants in declaration files',
    changes: ['NamedListsOfModules', 'BaseClassesInVariables'],
    files: {
      'main.ts': component('<lib-a></lib-a> <b own [a]="s" [b]="s"></b> <b other [a]="s"></b>', {
        imports: 'LibModule, Own, Other',
        before: "import { LibModule, Other, Own } from './widgets';",
        body: "s = 's';",
      }),
      'base.d.ts': `import * as i0 from '@angular/core';
export declare class Base {
  a: number;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Base, never, never, { "a": { "alias": "a"; "required": false; }; }, {}, never, never, true, never>;
}
export declare const Imported: typeof Base;
`,
      'widgets.d.ts': `import * as i0 from '@angular/core';
import { Base, Imported } from './base';
declare const Local: typeof Base;
export declare class Own extends Local {
  b: number;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Own, "[own]", never, { "b": { "alias": "b"; "required": false; }; }, {}, never, never, true, never>;
}
export declare class Other extends Imported {
  static ɵdir: i0.ɵɵDirectiveDeclaration<Other, "[other]", never, {}, {}, never, never, true, never>;
}
export declare class LibA {
  static ɵcmp: i0.ɵɵComponentDeclaration<LibA, "lib-a", never, {}, {}, never, never, true, never>;
}
export declare const LIST: readonly [typeof LibA];
export declare class LibModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<LibModule, never, never, typeof LIST>;
}
`,
    },
  },
  {
    name: 'spans of typeof',
    changes: ['SpansOfTypeofAndVoid'],
    files: main('{{ go(typeof a) }} {{ go(typeof (a)) }} {{ go(typeof typeof a) }}', {
      body: 'a = 1; go() {}',
    }),
  },
  {
    name: 'variables with an empty array',
    changes: [],
    files: main(
      `@let empty = []; {{ take(empty) }}
@let wrapped = (([])); {{ take(wrapped) }}
@let nested = [[]]; {{ take(nested) }}
@let either = count ? [] : []; {{ take(either) }}
<b (click)="take(empty); take(wrapped); take(nested); take(either)"></b>
@if ([]; as alias) { {{ take(alias) }} <b (click)="take(alias)"></b> }
@if (([]); as other) { <b (click)="other = [count]; take(other); other = ([]); take(other)"></b> }
@let written = []; <b (click)="written = ([]); take(written)"></b>`,
      { body: "count = 1; take(value: string) { return ''; }" },
    ),
  },
  {
    name: 'spans of void',
    changes: ['SpansOfTypeofAndVoid'],
    files: main('{{ go(void a) }}', { body: 'a = 1; go() {}' }),
  },
  {
    name: 'parentheses',
    changes: ['ParenthesizedExpressions'],
    files: main(
      '{{ go((a)) }} {{ go(((a + 1))) }} {{ -(a + missing) }} {{ (a || go)(1) }} {{ (go)(2) }} {{ (a ? 1 : 2).x }}',
      { body: 'a = 1; go() {}' },
    ),
  },
  {
    name: 'pipes in track expressions',
    changes: ['RejectsPipesInTrack'],
    files: main('@for (a of [1]; track a | p) { {{ a.missing }} }', {
      imports: 'P',
      before: "@Pipe({ name: 'p' }) export class P { transform(a: number) { return a; } }",
    }),
  },
  {
    name: 'object literals that are not strict',
    changes: ['ParenthesizedLiteralMaps'],
    options: { angularCompilerOptions: { strictLiteralTypes: false } },
    files: main('<b (click)="go({a: 2}); {a: missing}">{{ go(1, {a: 1}) }} {{ go([1]) }}</b>', {
      body: 'go() {}',
    }),
  },
  {
    name: 'object literals of arrow functions',
    changes: [],
    files: main('{{ go(() => ({a: missing})) }} {{ go({...a}, 1) }}', { body: 'go() {} a = {};' }),
  },
  {
    name: 'names of host bindings that are not of events',
    changes: [],
    files: main('', {
      metadata:
        " host: { '[style!:onclick]': '1', '[class!:onclick]': '1', '[class.a:onclick]': '1' },",
    }),
  },
  {
    name: 'pipes in host bindings',
    changes: [],
    files: main('', { metadata: " host: { '[title]': 'a | b' }," }),
  },
  {
    name: 'markers of interpolations',
    changes: [],
    files: main('<b title="a [[ missing ]] {{ missing }}">[[ missing ]]</b>', {
      metadata: "\n  // @ts-expect-error\n  interpolation: ['[[', ']]'],",
    }),
  },
  {
    name: 'the order of the exports of a file',
    changes: [],
    files: {
      ...values(
        ['{ ...all }', '{ ...types }'],
        "import * as all from './all'; import * as types from './types';",
      ),
      'all.ts': `export const first = 'a';
export class Second {}
export function third() {}
export enum Fourth { A }
export default function () {}
export const fifth = 'b', { sixth } = { sixth: 1 };
const seventh = 'c';
export { seventh, eighth };
function eighth() {}
export function ninth(): void;
export function ninth() {}
export * from './types';
`,
      'types.d.ts': `export declare const tenth: 'd';
export declare function eleventh(): void;
export interface Twelfth {}
declare function thirteenth(): void;
export { thirteenth as renamed };
export default class Named {}
`,
    },
  },
  {
    name: 'literal types of constants',
    changes: [],
    files: {
      ...values(
        ['[NEGATIVE]', '[OWN, TEXT]', '[PLUS]', '[IN, IN_TEXT]'],
        "import { IN, IN_TEXT, NEGATIVE, PLUS, TEXT } from './types';\ndeclare const OWN: -4;",
      ),
      'types.d.ts': `export declare const NEGATIVE: -4;
export declare const TEXT: \`text\`;
export declare const PLUS: -0.5;
export declare const IN: [-1];
export declare const IN_TEXT: readonly [\`text\`, 'text'];
`,
    },
  },
  {
    name: 'members of what a file is',
    changes: [],
    files: {
      ...values(
        [
          '[A, C]',
          'Kind.A',
          '[Kind]',
          'fn',
          '[B, D]',
          '[OfClass]',
          '[ofClass]',
          '[E, F]',
          '[typed, inner]',
        ],
        "import { A, C, Kind, fn } from './space';\n" +
          "import OfClass, { B, D } from './class';\n" +
          "import ofClass, { E, F } from './function';\n" +
          "import { inner, typed } from './named';",
      ),
      'space.d.ts': `declare namespace all { const A = 'a'; const C: 'c'; enum Kind { A = 'k' } function fn(): void; }
export = all;
`,
      'class.d.ts': `declare class Both { static own: 'own'; }
declare namespace Both { const B = 'b'; class D {} }
export = Both;
`,
      'function.d.ts': `declare function both(): void;
declare namespace both { const E = 'e'; enum F { A } }
export = both;
`,
      'named.d.ts': `declare namespace names { const NAME = 'name'; const TYPED: 'typed'; namespace inner { const X = 1; } }
export declare const typed: typeof names.NAME;
export declare const inner: typeof names.inner.X;
`,
    },
  },
  {
    name: 'namespaces with the name of something else',
    changes: [],
    files: {
      ...values(
        [
          'A',
          '[A, B, C, D, E]',
          '[Inner.G]',
          '[F, H, I, J]',
          'K',
          'L',
          '[Kind.A, Class.own]',
          '[Typed.Class]',
          '[Typed]',
        ],
        "import { Class, Kind, Parts, make } from './own';\n" +
          "import * as Typed from './types';\n" +
          'import A = Class.NAME; import B = make.NAME; import C = Kind.NAME;\n' +
          'import D = Class.Inner.NAME; import E = make.object; import Inner = Class.Inner;\n' +
          'import F = Typed.Class.NAME; import H = Typed.make.NAME; import I = Typed.Kind.NAME;\n' +
          'import J = Typed.make.inner; import K = Parts.Both.A; import L = Parts.Both.B;',
      ),
      'own.ts': `export class Class { static own = 'own'; }
export namespace Class {
  export const NAME = 'class';
  export namespace Inner { export const NAME = 'inner'; export class G {} }
}
export function make() { return 1; }
export namespace make { export const NAME = 'make'; export const object = { a: 'a' }; }
export enum Kind { A = 'a' }
export namespace Kind { export const NAME = 'kind'; }
export namespace Parts { export namespace Both { export const A = 'a'; } }
export namespace Parts { export namespace Both { export const B = 'b'; } }
`,
      'types.d.ts': `export declare class Class {}
export declare namespace Class { const NAME = 'class'; }
export declare function make(): void;
export declare namespace make { const NAME = 'make'; function inner(): void; }
export declare enum Kind { A = 'a' }
export declare namespace Kind { const NAME = 'kind'; }
`,
    },
  },
  {
    name: 'global values of declaration files',
    changes: [],
    options: { compilerOptions: { skipLibCheck: true } },
    files: {
      ...values(
        [
          'NAME',
          '[NAME, COUNT, TEXT, LIST, NOTHING, PLAIN, OF_NAME, NEVER_TYPED]',
          'Kind.A',
          "FLAG ? 'yes' : 1",
          '[Kind, Kind.A, `${Kind.A}`]',
          '[Space, Space.NAME]',
          'Space.Inner.B',
          'NAMED',
          'INNER.B',
          'TEXT',
          'make',
          'make()',
          'Class',
          '[Class, Class.NAME, Class.make]',
          '[document, (document as any).title]',
          '{ NAME, Kind, ...Kind, document }',
          '[...LIST, 1]',
          "(NAME as any).concat('-', LIST[1])",
          '[FIRST, FIRST_VALUE]',
          'Both.A',
          '[Merged, Merged.B]',
        ],
        'import NAMED = Space.NAME; import INNER = Space.Inner;',
      ),
      'first.d.ts': `declare const NAME: 'app-root';
declare const COUNT: 3;
declare let TEXT: string;
declare const LIST: readonly ['a', 'b'];
declare const NOTHING: null;
declare const PLAIN = 'plain';
declare const OF_NAME: typeof NAME;
declare const NEVER_TYPED;
declare const FLAG: true;
declare enum Kind { A = 'a', B = 'b' }
declare namespace Space { const NAME = 'name'; enum Inner { B = 'b' } }
declare function make(): string;
declare class Class { static readonly NAME: 'class'; static make(): void; }
declare const FIRST: 'one';
interface FIRST_VALUE { a: string }
declare namespace Both { const A = 'a'; }
declare namespace Merged { const A = 'a'; }
`,
      'second.d.ts': `declare const FIRST_VALUE: 'two';
declare namespace Both { const B = 'b'; }
declare enum Merged { B = 'b' }
`,
    },
  },
  {
    name: 'global values of scripts',
    changes: [],
    files: {
      ...values([
        'NAME',
        '[NAME, COUNT, LATER, OBJECT]',
        'OBJECT.b[1]',
        '[A, B]',
        '[Kind.C, Kind.D]',
        'Space.NAME',
        "say('a')",
        '[say, Class.make()]',
        '[arrow(), arrow]',
        '[LITERAL, TYPED]',
      ]),
      'script.ts': `const NAME = 'app-root';
const COUNT = 1 + 2;
let LATER: 'later';
const OBJECT = { a: 'x', b: [1, NAME] };
const { A, C: [B] } = { A: 'a', C: ['b'] };
enum Kind { C = 1 << 2, D = 'd' }
namespace Space { export const NAME = 'name'; }
function say(a: string) { return a + NAME; }
class Class { static make() { return 'made'; } }
const arrow = () => NAME;
declare const LITERAL: 'literal';
declare const TYPED: string;
`,
    },
  },
  {
    name: 'queries for members of global values',
    changes: [],
    files: {
      'main.ts': `// @ts-nocheck
import { ContentChildren, Directive, ViewChild } from '@angular/core';
@Directive({ selector: 'a' }) export class A { @ViewChild(VALUES.count) query; }
@Directive({ selector: 'b' }) export class B { @ViewChild(VALUES.name) query; }
@Directive({ selector: 'c' }) export class C { @ContentChildren(VALUES.mixed) query; }
@Directive({ selector: 'd' }) export class D { @ContentChildren(VALUES.names) query; }
@Directive({ selector: 'e' }) export class E { @ViewChild(VALUES.mixed[1]) query; }
@Directive({ selector: 'f' }) export class F { @ViewChild(Space.count) query; }
@Directive({ selector: 'g' }) export class G { @ViewChild(Space.Child) query; }
@Directive({ selector: 'h' }) export class H { @ViewChild(Names.First) query; }
@Directive({ selector: 'i' }) export class I { @ViewChild([Space.count]) query; }
`,
      'globals.ts': `const VALUES = { count: 5, name: 'x', mixed: ['x', 5], names: ['x', 'y'] };
namespace Space { export const count = 5; export class Child {} }
enum Names { First = 'x' }
`,
    },
  },
  {
    name: 'global values of modules',
    changes: [],
    options: { compilerOptions: { allowUmdGlobalAccess: true } },
    files: {
      ...values([
        '[NAME, PLAIN, LET, Kind.A, Space, make, Class]',
        'PLAIN',
        'NAME',
        'Kind.A',
        'OF_LOCAL',
        'own.NAME',
        '[own, own.Kind, own.Kind.A]',
        '{ ...own }',
      ]),
      'module.d.ts': `declare const LOCAL: 'local';
export {};
declare global {
  const NAME: 'app-root';
  const PLAIN = 'plain';
  let LET: 'let';
  enum Kind { A = 'a' }
  namespace Space { const NAME = 'name'; }
  function make(): string;
  class Class {}
  const OF_LOCAL: typeof LOCAL;
}
`,
      'named.d.ts': `export as namespace own;
export declare const NAME: 'own';
export declare enum Kind { A = 'own-kind' }
`,
    },
  },
  {
    name: 'values of ambient modules',
    changes: [],
    files: {
      ...values(
        [
          "FLAG ? 'yes' : 1",
          '[FLAG, TYPED, Kind, Kind.A, make, Class, Space]',
          'PLAIN',
          'Kind.A',
          'RENAMED',
          'plain',
          '[all, all.PLAIN]',
          '{ ...all }',
          'whole',
          'Deep.A',
          'again',
          '[AGAIN]',
          '[nothing, anything, none]',
          '[text]',
          '[literal, NAMED]',
          '[other]',
        ],
        "import plain, { FLAG, Kind, Class, PLAIN, RENAMED, Space, TYPED, make } from 'all';\n" +
          "import * as all from 'all';\n" +
          "import whole from 'whole';\n" +
          "import { Deep } from 'members';\n" +
          "import { Kind as AGAIN, PLAIN as again } from 'again';\n" +
          "import nothing, { anything } from 'none'; import * as none from 'none';\n" +
          "import text from './a.text'; import literal, { NAMED } from './b.literal';\n" +
          "import other from 'c!raw';",
      ),
      'types.d.ts': `declare module 'all' {
  export const FLAG: true;
  export const TYPED: 'typed';
  export const PLAIN = 'plain';
  export enum Kind { A = 'a' }
  export function make(): string;
  export class Class {}
  export namespace Space { const NAME = 'name'; }
  const LATE = 'late';
  export { LATE as RENAMED };
  export default PLAIN;
}
declare module 'whole' {
  const whole = 'whole';
  export = whole;
}
declare module 'members' {
  namespace members { enum Deep { A = 'deep' } }
  export = members;
}
declare module 'again' { export * from 'all'; }
declare module 'none';
declare module '*.text' { const text: string; export default text; }
declare module '*.literal' {
  const literal = 'literal';
  export default literal;
  export const NAMED = 'named';
}
declare module '*!raw';
`,
    },
  },
  {
    name: 'values that are added to modules',
    changes: [],
    files: {
      ...values(
        [
          '[OWN, ADDED, OTHER, Kind, more, Class]',
          'OWN',
          'ADDED',
          'Kind.A',
          'Both.B',
          '{ ...all }',
          '[AMBIENT, MORE]',
          '[THROUGH, INDEX]',
          '[OF_OWN, OF_LOCAL, OF_OTHER]',
          'OF_LOCAL',
        ],
        "import { ADDED, Both, Class, Kind, OF_LOCAL, OF_OTHER, OF_OWN, OTHER, OWN, more } from './own';\n" +
          "import * as all from './own';\n" +
          "import { AMBIENT, MORE } from 'ambient';\n" +
          "import { ADDED as THROUGH, INDEX } from './index';",
      ),
      'own.ts': `export const OWN = 'own';
export class Class { static own = 1; }
export enum Kind { A = 'a' }
`,
      'index.ts': "export * from './own';\n",
      'other.ts': "export const OWN = 1;\nexport const FROM_OTHER = 'from-other';\n",
      'added.ts': `// @ts-nocheck
import './own';
import { FROM_OTHER, OWN } from './other';
const LOCAL = 'local';
declare module './own' {
  const OF_OWN = OWN;
  const OF_LOCAL = LOCAL;
  const OF_OTHER = FROM_OTHER;
  const ADDED = 'added';
  const OTHER: 'other';
  enum Kind { B = 'b' }
  enum Both { B = 'both' }
  function more(): void;
}
declare module './index' { const INDEX = 'index'; }
declare module 'ambient' { const MORE = 'more'; }
`,
      'ambient.d.ts': "declare module 'ambient' { const AMBIENT = 'ambient'; }\n",
    },
  },
  {
    name: 'namespaces that more than one file declares',
    changes: [],
    files: {
      ...values(
        ['A', 'B', 'C', '[D, E, F]', '[G, H, I]', '[J, K, L]', 'TYPES[0]', '[TYPES]'],
        "import { make, Class, Space } from 'ambient';\n" +
          "import { Own, own } from './own';\n" +
          'import A = Global.A; import B = Global.B; import C = Global.C; import D = Global.Inner.D;\n' +
          'import E = globalMake.E; import F = GlobalKind.F; import G = Space.G;\n' +
          'import H = make.H; import I = Class.I; import J = Own.J; import K = own.K;\n' +
          'import L = Global.Inner.L;\n' +
          'declare const TYPES: [typeof Global.B, typeof Global.Inner.D, typeof Space.G, typeof make.H];',
      ),
      'first.d.ts': `declare namespace Global { const A = 'a'; namespace Inner { const L = 'l'; } }
declare function globalMake(): void;
declare enum GlobalKind { A }
declare module 'ambient' {
  export namespace Space { const A = 'a'; }
  export function make(): void;
  export class Class {}
}
`,
      'second.d.ts': `declare namespace Global { const B = 'b'; namespace Inner { const D = 'd'; } }
declare namespace globalMake { const E = 'e'; }
declare namespace GlobalKind { const F = 'f'; }
declare module 'ambient' {
  export namespace Space { const G = 'g'; }
  export namespace make { const H = 'h'; }
  export namespace Class { const I = 'i'; }
}
`,
      'own.ts': `export namespace Own { export const A = 'a'; }
export function own() {}
`,
      'added.ts': `import './own';
declare module './own' {
  namespace Own { const J = 'j'; }
  namespace own { const K = 'k'; }
}
declare global { namespace Global { const C = 'c'; } }
`,
    },
  },
  {
    name: 'namespaces of the libraries of TypeScript',
    changes: [],
    files: {
      ...values(
        [
          'A',
          'B.A',
          'C',
          'D',
          '[A, B, C, D, E, F]',
          'TYPES[0]',
          'TYPES[1]',
          '[TYPES]',
          'Intl.NAME',
        ],
        "import { REEXPORTED } from './other';\n" +
          'import A = Intl.NAME; import B = Intl.Kind; import C = Reflect.KEY; import D = CSS.NAME;\n' +
          'import E = Intl.Inner.make; import F = REEXPORTED;\n' +
          'declare const TYPES: [typeof Intl.NAME, typeof Reflect.KEY];',
      ),
      'script.d.ts': `declare namespace Intl {
  const NAME = 'intl';
  enum Kind { A = 'kind' }
  namespace Inner { function make(): void; }
}
declare namespace CSS { const NAME = 'css'; }
`,
      'module.ts': "export {};\ndeclare global { namespace Reflect { const KEY = 'key'; } }\n",
      'other.ts': 'export import REEXPORTED = Intl.Inner;\n',
    },
  },
  {
    name: 'classes of global and ambient declarations',
    changes: [],
    files: {
      'main.ts': `import { Component, Directive, NgModule } from '@angular/core';
import { AmbientDirective, AmbientModule } from 'widgets';
import * as widgets from 'widgets';
const LIST = [GlobalDirective, AmbientDirective];
@Component({ selector: 'app-a', imports: [GlobalDirective], template: '<b global [a]="text"></b>' })
export class A { text = ''; }
@Component({ selector: 'app-b', imports: [LIST], template: '<b global [a]="text"></b><b ambient [b]="text"></b>' })
export class B { text = ''; }
@Component({ selector: 'app-c', imports: [widgets.AmbientDirective], template: '<b ambient [b]="text"></b>' })
export class C { text = ''; }
@Component({ selector: 'app-d', imports: [GlobalModule], template: '<b global [a]="text"></b>' })
export class D { text = ''; }
@Component({ selector: 'app-e', imports: [AmbientModule], template: '<b ambient [b]="text"></b>' })
export class E { text = ''; }
@Component({ selector: 'app-f', imports: [GlobalClass], template: '' })
export class F {}
@Directive({ selector: '[own]' })
export class Own extends GlobalDirective {}
@Component({ selector: 'app-g', imports: [Own], template: '<b own [a]="text"></b>' })
export class G { text = ''; }
@Directive({ selector: '[host]', hostDirectives: [{ directive: GlobalDirective, inputs: ['a'] }] })
export class Host {}
@Component({ selector: 'app-h', imports: [Host], template: '<b host [a]="text"></b>' })
export class H { text = ''; }
@NgModule({ imports: [GlobalModule], exports: [AmbientModule] }) export class Module {}
`,
      'global.d.ts': `import * as i0 from '@angular/core';
declare global {
  class GlobalDirective {
    a: number;
    static ɵdir: i0.ɵɵDirectiveDeclaration<GlobalDirective, "[global]", never, { "a": { "alias": "a"; "required": false; }; }, {}, never, never, true, never>;
  }
  class GlobalModule {
    static ɵmod: i0.ɵɵNgModuleDeclaration<GlobalModule, never, never, [typeof GlobalDirective]>;
  }
}
`,
      'script.d.ts': `declare class GlobalClass {}
`,
      'widgets.d.ts': `declare module 'widgets' {
  import { ɵɵDirectiveDeclaration, ɵɵNgModuleDeclaration } from '@angular/core';
  export class AmbientDirective {
    b: number;
    static ɵdir: ɵɵDirectiveDeclaration<AmbientDirective, "[ambient]", never, { "b": { "alias": "b"; "required": false; }; }, {}, never, never, true, never>;
  }
  export class AmbientModule {
    static ɵmod: ɵɵNgModuleDeclaration<AmbientModule, never, never, [typeof AmbientDirective]>;
  }
}
`,
    },
  },
  {
    name: 'global functions as transforms',
    changes: [],
    options: { compilerOptions: { skipLibCheck: true } },
    files: {
      'main.ts': `import { Component, Directive, Input } from '@angular/core';
import { ofModule, ofHidden } from 'functions';
@Directive({ selector: '[a]' }) export class A { @Input({ transform: ofText }) a = 1; }
@Directive({ selector: '[b]' }) export class B { @Input({ transform: ofModule }) b = 1; }
@Directive({ selector: '[c]' }) export class C { @Input({ transform: untyped }) c = 1; }
@Directive({ selector: '[d]' }) export class D { @Input({ transform: generic }) d = 1; }
@Directive({ selector: '[e]' }) export class E { @Input({ transform: ofLocal }) e = 1; }
@Directive({ selector: '[f]' }) export class F { @Input({ transform: ofHidden }) f = 1; }
@Component({ selector: 'app-main', imports: [A, B], template: '<b [a]="1" [b]="2"></b>' })
export class Main {}
`,
      'functions.d.ts': `declare function ofText(value: string): number;
declare function untyped(value): number;
declare function generic<T>(value: T): number;
interface Local { a: string }
declare function ofLocal(value: Local): number;
declare module 'functions' {
  export function ofModule(value: 'a' | 'b'): number;
  interface Hidden { a: string }
  export function ofHidden(value: Hidden): number;
}
`,
    },
  },
  {
    name: 'constructors with global types',
    changes: [],
    options: { angularCompilerOptions: { strictInjectionParameters: true } },
    files: {
      'main.ts': `import { Injectable } from '@angular/core';
import { OfClass, OfInterface, OfSpace } from 'types';
@Injectable() export class A { constructor(a: GlobalClass, b: GlobalEnum, c: OfClass, d: Space.Class) {} }
@Injectable() export class B { constructor(a: GlobalInterface) {} }
@Injectable() export class C { constructor(a: Alias) {} }
@Injectable() export class D { constructor(a: ConstEnum) {} }
@Injectable() export class E { constructor(a: Space.Interface) {} }
@Injectable() export class F { constructor(a: OfInterface) {} }
@Injectable() export class G { constructor(a: OfSpace.Interface) {} }
@Injectable() export class H { constructor(a: Both) {} }
`,
      'types.d.ts': `declare class GlobalClass {}
declare enum GlobalEnum { A }
interface GlobalInterface { a: string }
type Alias = string;
declare const enum ConstEnum { A }
declare namespace Space { interface Interface { a: string } class Class {} }
interface Both { a: string }
declare const Both: { new (): Both };
declare module 'types' {
  export class OfClass {}
  export interface OfInterface { a: string }
  export namespace OfSpace { interface Interface { a: string } }
}
`,
    },
  },
  {
    name: 'operators with an import that has no value',
    changes: [],
    files: {
      'main.ts': `// @ts-nocheck
import { Directive } from '@angular/core';
import { GONE, KNOWN } from './values';
import NOTHING from './nothing';
const pick = (first, second) => first || second;
function choose(first, second) { return first && second || 'none'; }
@Directive({ selector: 'a' || GONE }) export class A {}
@Directive({ selector: 'b' || NOTHING }) export class B {}
@Directive({ selector: '' && GONE }) export class C {}
@Directive({ selector: KNOWN || GONE }) export class D {}
@Directive({ selector: choose('e', GONE) }) export class E {}
@Directive({ selector: true ? 'f' : GONE }) export class F {}
@Directive({ selector: 'g' || KNOWN }) export class G {}
`,
      'values.ts': "export const KNOWN = '[known]';\n",
    },
  },
  {
    name: 'aliases that lead nowhere',
    changes: [],
    files: {
      'main.ts': `// @ts-nocheck
import { Directive } from '@angular/core';
import exported, { ALIAS, CHAIN, DEEP, KNOWN, VALUE } from './values';
import { ADDED } from './own';
@Directive({ selector: exported }) export class A {}
@Directive({ selector: ALIAS }) export class B {}
@Directive({ selector: CHAIN }) export class C {}
@Directive({ selector: DEEP }) export class D {}
@Directive({ selector: KNOWN }) export class E {}
@Directive({ selector: VALUE }) export class F {}
@Directive({ selector: ADDED }) export class G {}
@Directive({ selector: LATER }) export class H {}
import LATER = nowhere.VALUE;
`,
      'own.ts': 'export const OWN = 1;\n',
      'values.ts': `// @ts-nocheck
import './own';
namespace Space { export const KNOWN = '[known]'; export import DEEP = nowhere.VALUE; }
import ALIAS = Space.GONE;
import CHAIN = ALIAS;
import DEEP = Space.DEEP;
import KNOWN = Space.KNOWN;
export { ALIAS, CHAIN, DEEP, KNOWN };
export const VALUE = ALIAS;
export default Space.DEEP;
declare module './own' { const ADDED = ALIAS; }
`,
    },
  },
  {
    name: 'NgModules of generic functions',
    changes: [],
    files: {
      'main.ts': `// @ts-nocheck
import { ModuleWithProviders, NgModule } from '@angular/core';
import { hiding, naming, Ui } from './ui';
declare function own<Ui>(module: Ui): ModuleWithProviders<Ui>;
declare function other<T>(module: T): ModuleWithProviders<Ui>;
declare function literal<Ui>(module: Ui): ModuleWithProviders<any> & { ngModule: Ui };
declare function query<Ui>(module: Ui): ModuleWithProviders<any> & { ngModule: typeof Ui };
function withBody<Ui>(module: Ui): ModuleWithProviders<Ui> { return { ngModule: module }; }
class Statics { static of<Ui>(module: Ui): ModuleWithProviders<Ui> { return null; } }
@NgModule({ imports: [own(Ui)] }) export class A {}
@NgModule({ imports: [other(Ui)] }) export class B {}
@NgModule({ imports: [literal(Ui)] }) export class C {}
@NgModule({ imports: [query(Ui)] }) export class D {}
@NgModule({ imports: [withBody(Ui)] }) export class E {}
@NgModule({ imports: [Statics.of(Ui)] }) export class F {}
@NgModule({ imports: [hiding(Ui)] }) export class G {}
@NgModule({ imports: [naming(Ui)] }) export class H {}
`,
      'ui.ts': `// @ts-nocheck
import { ModuleWithProviders, NgModule } from '@angular/core';
@NgModule({}) export class Ui {}
export declare function hiding<Ui>(module: Ui): ModuleWithProviders<Ui>;
export declare function naming<T>(module: T): ModuleWithProviders<Ui>;
`,
    },
  },
  {
    name: 'brackets in comments behind the name of a property',
    changes: [],
    files: {
      'main.ts': `// @ts-nocheck
import { Directive } from '@angular/core';
declare const name: any;
@Directive({ selector: 'a', host: { [name /* ] */]: '1' } }) export class A {}
@Directive({ selector: 'b', host: { /* [ */ [ /* ] */ name // ]
  ]: '1' } }) export class B {}
@Directive({ selector: 'c', host: { [(name /* ) ] */ ) /* ] */ ]: '1' } }) export class C {}
@Directive({ selector: 'd', host: { [name[0]]: '1' } }) export class D {}
const HOST = { [name /* ] */ ]: 'e' };
@Directive({ selector: HOST.selector }) export class E {}
`,
    },
  },
  {
    name: 'holes in lists',
    changes: ['ElementsOfWrongImports'],
    files: {
      'main.ts': `// @ts-nocheck
import { Component, NgModule } from '@angular/core';
import { LIST, Ui } from './ui';
const HOLES = [(Ui) /* , ) */ , /* , */ , // ,
  , ];
@NgModule({ imports: [, Ui] }) export class A {}
@NgModule({ imports: [ /* , */ , Ui] }) export class B {}
@NgModule({ imports: [Ui, , Ui] }) export class C {}
@NgModule({ imports: [...[Ui], /* , */ ,] }) export class D {}
@NgModule({ imports: HOLES }) export class E {}
@NgModule({ exports: [Ui, LIST] }) export class F {}
@NgModule({ declarations: [,] }) export class G {}
@NgModule({ bootstrap: [,] }) export class H {}
@Component({ selector: 'app-i', template: '', imports: [, Ui] }) export class I {}
@Component({ selector: 'app-j', template: '', imports: [[Ui, , Ui]] }) export class J {}
`,
      'ui.ts': `// @ts-nocheck
import { NgModule } from '@angular/core';
@NgModule({}) export class Ui {}
export const LIST = [Ui, , Ui];
`,
    },
  },
  {
    name: 'providers with fields of a compiled class',
    changes: [],
    options: { angularCompilerOptions: { strictInjectionParameters: true } },
    files: {
      'main.ts': `// @ts-nocheck
import { Component, Directive } from '@angular/core';
import { Foreign, ForeignPlain } from './services';
class Prov { static ɵprov = 1; constructor(name: string) {} }
class Fac { static ɵfac() {} constructor(name: string) {} }
class Quoted { static 'ɵprov': unknown; constructor(name: string) {} }
class Other { static ɵcmp = 1; constructor(name: string) {} }
class Instance { ɵprov = 1; constructor(name: string) {} }
class Marked { static ɵprov = 1; @Reflect.metadata('a', 1) b = 1; constructor(name: string) {} }
class Known { static ɵfac = 1; constructor(name: Prov) {} }
class Between extends Prov {}
@Component({ selector: 'app-a', template: '', providers: [Prov, Fac, Quoted, Foreign] })
export class A {}
@Component({ selector: 'app-b', template: '', providers: [Other, Instance, ForeignPlain] })
export class B {}
@Component({ selector: 'app-c', template: '', providers: [Marked, { provide: 1, useClass: Prov }] })
export class C {}
@Directive({ selector: '[d]' }) export class D extends Prov {}
@Directive({ selector: '[e]' }) export class E extends Known {}
@Directive({ selector: '[f]' }) export class F extends Other {}
@Directive({ selector: '[g]' }) export class G extends Between {}
@Directive({ selector: '[h]' }) export class H extends Foreign {}
@Directive({ selector: '[i]' }) export class I extends Marked {}
@Directive({ selector: '[j]' }) export abstract class J extends Prov {}
`,
      'services.ts': `export class Foreign { static ɵprov = 1; constructor(name: string) {} }
export class ForeignPlain { constructor(name: string) {} }
`,
    },
  },
  {
    name: 'constructors of compiled classes without strictInjectionParameters',
    changes: [],
    options: { angularCompilerOptions: { strictInjectionParameters: false } },
    files: {
      'main.ts': `// @ts-nocheck
import { Directive } from '@angular/core';
class Prov { static ɵprov = 1; constructor(name: string) {} }
class Other { static ɵcmp = 1; constructor(name: string) {} }
@Directive({ selector: '[a]' }) export class A extends Prov {}
@Directive({ selector: '[b]' }) export class B extends Other {}
`,
    },
  },
  {
    name: 'pipes of deferredImports in and outside of @defer',
    changes: ['DeferredImportsByBlock'],
    files: {
      'later.ts': LATER,
      ...main(
        `@defer (when 1 | later) { {{ 'a' | later }} } @placeholder { <b [title]="1 | later"></b> }
{{ 1 | later }}`,
        {
          before: DEFERRED,
          metadata: ' // @ts-ignore\n  deferredImports: [Later, LaterPipe],',
        },
      ),
      'inside.ts': component("@defer { {{ 'a' | later }} @if (1 | later) { {{ 'b' | later }} } }", {
        before: DEFERRED,
        metadata: ' // @ts-ignore\n  deferredImports: [Later, LaterPipe],',
      }),
      'blocks.ts': component("@defer (name a) { {{ 'a' | later }} } {{ 1 | later }}", {
        before: DEFERRED,
        metadata: ' // @ts-ignore\n  deferredImports: { a: [Later, LaterPipe] },',
      }),
    },
  },
  {
    name: 'deferredImports whose import is needed for the names of members',
    changes: [],
    files: Object.fromEntries([
      ['later.ts', LATER.replace('Later {}', 'Later { static readonly key = "a"; }')],
      ...[
        'export interface I { [Later.key]: string }',
        'export interface I { [Later.key](): void; get [Later.key](): 1 }',
        'export declare namespace N { interface I { [Later.key]?: string } }',
        'declare global { interface I { [Later.key]: 1 } }',
        "declare module './later' { interface I { [Later.key]: 1 } }",
        "declare module './nowhere' { interface I { [Later.key]: 1 } }",
        'export interface I extends Record<string, Later> { a: { [Later.key]: 1 }; b(c: Later): Later }',
        'export type T = { [Later.key]: string };',
        'export abstract class A { abstract [Later.key]: string }',
        'export class A { declare [Later.key]?: string }',
        'export class A { declare a: { [Later.key]: string } }',
        'export import Key = Later.key;',
        'import Same = Later;',
      ].flatMap((use, index) => {
        const file = (template, field) =>
          component(template, {
            before: "import { Later } from './later';",
            metadata: ` // @ts-ignore\n  deferredImports: ${field},`,
          }) + `// @ts-ignore\n${use}\n`
        return [
          [`list${index}.ts`, file('@defer { <app-later /> }', '[Later]')],
          [`block${index}.ts`, file('@defer (name a) { <app-later /> }', '{ a: [Later] }')],
        ]
      }),
    ]),
  },
  {
    name: 'deferredImports whose import has the name of a namespace or of another export',
    changes: [],
    options: { compilerOptions: { paths: { 'app/*': ['./*'] } } },
    files: Object.fromEntries([
      ['later.ts', LATER.replace('Later {}', 'Later { static readonly key = "a"; }')],
      [
        'spaces.ts',
        LATER +
          'export namespace Later { export const key = "a"; export namespace In { export const z = 1; } }\n',
      ],
      ['augmented.ts', LATER],
      [
        'augments.ts',
        "import './augmented';\ndeclare module './augmented' { namespace Later { const key: 'a'; } }\n",
      ],
      [
        'barrel.ts',
        "export * from './spaces';\nexport { LaterPipe as Renamed } from './spaces';\n",
      ],
      ['only-types.ts', LATER + 'export namespace Later { export type key = 1; }\n'],
      [
        'own.ts',
        LATER.replace(
          'export class Later {}',
          'class Later { static readonly key = "a"; }\nexport { Later };',
        ),
      ],
      [
        'main-export.ts',
        LATER.replace(
          'export class Later {}',
          'export default class Later { static readonly key = "a"; }',
        ),
      ],
      ['value.ts', 'export const Later = { key: "b" } as const;\n'],
      ['value-in-block.ts', 'export const other = 1;\n'],
      [
        'adds-value.ts',
        "import './value-in-block';\ndeclare module './value-in-block' { const Later: { key: 'b' }; }\n",
      ],
      ['type.ts', 'export interface Later { key: 1 }\n'],
      ['named.ts', "const Value = { key: 'b' } as const;\nexport { Value as Later };\n"],
      [
        'alias.ts',
        "namespace A { export const B = { key: 'b' } as const; }\nexport import Later = A.B;\n",
      ],
      [
        'ambient.d.ts',
        "declare module 'ambient' { export const Later: { key: 'b' }; }\ndeclare module 'empty' { export const other: 1; }\n",
      ],
      ...[
        // `import =` looks for a namespace.
        ["{ Later } from './spaces'", 'import Key = Later.key; export const a = Key;'],
        ["{ Later } from './spaces'", 'export import Same = Later;'],
        ["{ Later } from './spaces'", 'import Deep = Later.In.z; export const a = Deep;'],
        ["{ Later } from './augmented'", 'import Key = Later.key; export const a = Key;'],
        ["{ Later } from './barrel'", 'import Key = Later.key; export const a = Key;'],
        ["{ Later } from './only-types'", 'import Key = Later.key; export type A = Key;'],
        ["{ Later } from 'app/spaces'", 'import Key = Later.key; export const a = Key;'],
        ["{ Later } from './later'", 'import Key = Later.key; export const a = Key;'],
        ["{ Later } from './own'", 'export import Same = Later;'],
        // A `declare module` has the exports of the module that it adds to.
        ["{ Later } from './later'", './later.js'],
        ["{ Later } from './later'", 'app/later'],
        ["{ Later } from './later'", './sub/../later'],
        ["{ Later } from 'app/later'", './later'],
        ["{ Later } from './own'", './own'],
        ["{ Later } from './own'", './later'],
        ["Later from './main-export'", './main-export'],
        ["{ Later } from './spaces'", './barrel'],
        ["{ Later } from './later'", './value'],
        ["{ Later } from './later'", './value-in-block'],
        ["{ Later } from './later'", './type'],
        ["{ Later } from './later'", './named'],
        ["{ Later } from './later'", './alias'],
        ["{ Later } from './later'", 'ambient'],
        ["{ Later } from './later'", 'empty'],
      ].flatMap(([names, code], index) => {
        const use = code.includes(' ')
          ? code
          : `declare module '${code}' { interface I { [Later.key]: 1 } }`
        const file = (template, field) =>
          component(template, {
            before: `import ${names};`,
            metadata: ` // @ts-ignore\n  deferredImports: ${field},`,
          }) + `// @ts-ignore\n${use}\n`
        return [
          [`list${index}.ts`, file('@defer { <app-later /> }', '[Later]')],
          [`block${index}.ts`, file('@defer (name a) { <app-later /> }', '{ a: [Later] }')],
        ]
      }),
    ]),
  },
  {
    name: 'classes with fields of a compiled class whose decorator has an error',
    changes: [],
    options: { angularCompilerOptions: { strictInjectionParameters: true } },
    files: (() => {
      const decorators = [
        '',
        "@Directive({ selector: '[x]' })",
        '@Directive()',
        "@Component({ selector: 'x', template: '' })",
        "@Pipe({ name: 'x' })",
        '@Injectable()',
        "@Injectable({ providedIn: 'root', useValue: 1 })",
        '@NgModule({})',
        "@Injectable() @Directive({ selector: '[x]' })",
        '@Directive({ selector: 1 })',
        '@Injectable(1)',
        "@Component({ selector: 'x', template: '', imports: [Plain] })",
        "@Component({ selector: 'x', template: '', imports: 1 })",
        '@NgModule({ imports: [Plain] })',
        '@NgModule({ exports: [Late] })',
        "@Directive({ selector: '[x]', standalone: false })",
      ]
      const constructors = [
        ['', 'constructor(a: Shape) {}'],
        ['static ɵprov = 1;', 'constructor(a: Shape) {}'],
        ['static ɵfac = 1;', 'constructor(a: Gone) {}'],
        ['static ɵprov = 1;', 'constructor(a: Token) {}'],
        ['static ɵprov = 1;', 'constructor(a: string) {}'],
      ]
      const names = []
      const classes = decorators.flatMap((decorator, index) =>
        constructors.map(([field, constructor], place) => {
          const name = `X${index}_${place}`
          names.push(name)
          return `${decorator} export class ${name} { ${field} ${constructor} }
@Directive({ selector: '[y]' }) export class Y${index}_${place} extends ${name} {}
`
        }),
      )
      return {
        'main.ts': `// @ts-nocheck
import { Component, Directive, Injectable, NgModule, Pipe } from '@angular/core';
import { Gone, Shape, Token } from './other';
class Plain {}
@Directive({ selector: '[late]', standalone: false }) export class Late {}
@NgModule({ declarations: [Late, ${names.filter((name) => name.startsWith('X15_')).join(', ')}] })
export class Declares {}
@NgModule({ declarations: [${names.filter((name) => name.startsWith('X15_')).join(', ')}] })
export class DeclaresToo {}
${classes.join('')}@Component({ selector: 'app-z', template: '', providers: [${names.join(', ')}] })
export class Z {}
`,
        'other.ts': 'export interface Shape { a: 1 }\nexport class Token {}\n',
      }
    })(),
  },
]
