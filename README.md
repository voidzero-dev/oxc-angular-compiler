# OXC Angular Compiler

> [!WARNING]
> This project is in an experimental stage and is actively seeking maintainers.

A high-performance Angular template compiler written in Rust, leveraging the [Oxc](https://github.com/oxc-project/oxc) infrastructure for blazing-fast compilation.

## Features

- **Rust-Powered Performance** - Native compilation via NAPI-RS for maximum speed
- **Vite Integration** - First-class Vite plugin with full HMR support
- **Follows ngtsc** - Output and errors are compared with those of `@angular/compiler-cli`
- **Full Angular Support** - Components, directives, pipes, injectables, and NgModules
- **Hot Module Replacement** - Fast refresh for templates and styles during development
- **Style Encapsulation** - ViewEncapsulation.Emulated, None, and ShadowDom support
- **i18n Ready** - `i18n` attributes and `$localize`, with the message IDs of the Angular CLI
- **Build Optimizations** - Constant folding, pure function extraction, unused code removal
- **Type Checking** - `oxc-ngc` reports what `ngc --noEmit` reports, templates included, and
  so does the Vite plugin with `typeCheck: true`
  ([more](napi/angular-compiler/README.md#type-checking))
- **Migration** - [A guide](napi/angular-compiler/README.md#migrating-from-the-angular-cli) for
  projects of the Angular CLI, and a
  [skill](napi/angular-compiler/skills/migrate-from-angular-cli/SKILL.md) that lets a coding agent do
  it
- **Upgrading** - [What to do](napi/angular-compiler/README.md#upgrading-from-00x) when you come from
  version 0.0.x

## Installation

```bash
npm install -D @oxc-angular/vite vite
# or
pnpm add -D @oxc-angular/vite vite
# or
yarn add -D @oxc-angular/vite vite
```

## Quick Start

### Vite Plugin

```typescript
// vite.config.mts

import { angular } from '@oxc-angular/vite'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [
    angular({
      // The tsconfig that names the files of the app
      tsconfig: 'tsconfig.app.json',
      // Type errors, those of templates too, in the terminal, over the page and in builds
      typeCheck: true,
    }),
  ],
})
```

Vite starts from an `index.html` in the root of the project, which loads `/src/main.ts` and the global
styles. The [migration guide](napi/angular-compiler/README.md#migrating-from-the-angular-cli) has the
steps for a project of the Angular CLI, and the
[README of the package](napi/angular-compiler/README.md) all options.

### Programmatic API

```typescript
import { compileTemplate, transformAngularFile } from '@oxc-angular/vite/api'

// Compile a template string
const result = await compileTemplate(
  '<div>{{ message }}</div>',
  'AppComponent',
  'app.component.ts',
  {
    angularVersion: { major: 21, minor: 0, patch: 0 },
    hmr: false,
  },
)

console.log(result.code)

// Transform an entire Angular file
const transformed = await transformAngularFile(
  `
  import { Component } from '@angular/core';

  @Component({
    selector: 'app-root',
    template: '<h1>Hello {{ name }}</h1>',
  })
  export class AppComponent {
    name = 'World';
  }
  `,
  'app.component.ts',
)

console.log(transformed.code)
```

## API Reference

### `compileTemplate(template, componentName, filePath, options?)`

Compiles an Angular template string to JavaScript.

| Parameter       | Type               | Description                  |
| --------------- | ------------------ | ---------------------------- |
| `template`      | `string`           | The HTML template string     |
| `componentName` | `string`           | Name of the component class  |
| `filePath`      | `string`           | Path to the component file   |
| `options`       | `TransformOptions` | Optional compilation options |

Returns: `Promise<TemplateCompileResult>`

### `transformAngularFile(source, filename, options?, resolvedResources?, moduleCache?)`

Transforms an Angular TypeScript file, compiling any component templates.

| Parameter           | Type                | Description                                          |
| ------------------- | ------------------- | ---------------------------------------------------- |
| `source`            | `string`            | The TypeScript source code                           |
| `filename`          | `string`            | Path to the source file                              |
| `options`           | `TransformOptions`  | Optional compilation options                         |
| `resolvedResources` | `ResolvedResources` | Contents of its `templateUrl` and `styleUrl` files   |
| `moduleCache`       | `ModuleCache`       | Speeds up `resolveImportedValues` for a set of files |

Returns: `Promise<TransformResult>`

### Transform Options

```typescript
interface TransformOptions {
  // Version of the Angular runtime that the output is for (default: the latest)
  angularVersion?: AngularVersion // { major, minor, patch, prerelease? }

  // Enable Hot Module Replacement
  hmr?: boolean

  // With `hmr`, compile each template again for the values of `templateUpdates` (default: true)
  hmrTemplateCode?: boolean

  // Evaluate decorator metadata imported from other files, and leave out imports
  // and exports of their types (as ngtsc does)
  resolveImportedValues?: boolean
  // The directory of the file, to resolve its imports from
  baseDir?: string
  tsconfigPath?: string

  // i18n configuration (note the capital N, as the N-API bindings generate it)
  i18NUseExternalIds?: boolean
}
```

These are the most common ones. The
[README of the package](napi/angular-compiler/README.md#transform-options) lists
all of them, and the options of the Vite plugin.

## Architecture

The compiler implements a 6-stage pipeline:

```
HTML Template
      ↓
   PARSING        → HTML AST
      ↓
  TRANSFORM       → R3 AST (Angular's internal representation)
      ↓
  INGESTION       → Intermediate Representation (IR)
      ↓
TRANSFORMATION    → 75 optimization phases
      ↓
   EMISSION       → Output AST
      ↓
CODE GENERATION   → JavaScript
```

### Core Modules

| Module      | Purpose                                |
| ----------- | -------------------------------------- |
| `parser`    | HTML and expression parsing            |
| `transform` | HTML to R3 AST transformation          |
| `ir`        | Intermediate Representation operations |
| `pipeline`  | 75 transformation phases               |
| `output`    | JavaScript code generation             |
| `hmr`       | Hot Module Replacement support         |
| `styles`    | CSS processing and encapsulation       |
| `i18n`      | Internationalization support           |

## Platform Support

Pre-built binaries are available for:

| Platform | Architecture                                |
| -------- | ------------------------------------------- |
| macOS    | Apple Silicon (aarch64), Intel (x86_64)     |
| Windows  | x86_64, aarch64                             |
| Linux    | x86_64 (glibc, musl), aarch64 (glibc, musl) |

### Requirements

- Node.js 20.19.0+ or 22.12.0+
- Vite 8.0.0+ (for Vite plugin)
- Angular 19.0+

## Development

### Prerequisites

- Rust 1.101+
- Node.js 20.19.0+
- pnpm

### Setup

```bash
# Clone the repository
git clone https://github.com/voidzero-dev/oxc-angular-compiler.git
cd oxc-angular-compiler

# Install dependencies
pnpm install

# Initialize submodules
git submodule update --init

# Build NAPI bindings
pnpm build

# Run tests
pnpm test
```

### Development Commands

```bash
# Build (development)
pnpm build-dev

# Run Rust tests
cargo test

# Run Node.js tests
pnpm test

# Run E2E tests
pnpm test:e2e

# Run conformance tests against Angular
cargo run -p oxc_angular_conformance

# Start playground
pnpm playground
```

### Project Structure

```
oxc-angular-compiler/
├── crates/
│   ├── oxc_angular_compiler/     # Core Rust compiler
│   ├── oxc_angular_typecheck/    # Type checking of a project (`oxc-ngc`)
│   ├── oxc_angular_project/      # Index of the classes of a project
│   ├── oxc_angular_tcb/          # The code whose types are checked for templates
│   ├── oxc_angular_binder/       # What the names of a template stand for
│   ├── angular_benchmark/        # Benchmarks
│   └── angular_conformance/      # Conformance testing
├── napi/
│   └── angular-compiler/
│       ├── src/                  # NAPI bindings
│       ├── vite-plugin/          # Vite plugin (TypeScript)
│       ├── e2e/                  # E2E tests
│       └── test/                 # Integration tests
└── Cargo.toml                    # Rust workspace
```

## Benchmarks

### Bitwarden Web Vault (Cold Production Build)

Measured with a version before 0.1.0 on Apple M3 Max (16 cores, 128 GB RAM), Node.js 22.22.0, 3 iterations averaged.

| Builder                      | Average   | Speedup   |
| ---------------------------- | --------- | --------- |
| Vite + OXC Angular Compiler  | **4.55s** | **20.7x** |
| Webpack + `@ngtools/webpack` | 1m 34.2s  | baseline  |

### Running Benchmarks

```bash
cd napi/angular-compiler/benchmarks/bitwarden

# Install dependencies
pnpm install

# Run full benchmark (cold + incremental, 3 iterations)
pnpm benchmark

# Cold build only
pnpm benchmark --cold

# Vite/OXC only (no baseline comparison)
pnpm benchmark --vite-only

# Custom iteration count
pnpm benchmark --iterations=5
```

See `napi/angular-compiler/benchmarks/` for additional benchmark targets.

## Contributing

Contributions are welcome! Please read the contributing guidelines before submitting pull requests.

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

## Related Projects

- [Oxc](https://github.com/oxc-project/oxc) - The JavaScript Oxidation Compiler
- [Angular](https://github.com/angular/angular) - The Angular framework
- [Vite](https://github.com/vitejs/vite) - Next generation frontend tooling

## Acknowledgments

- The [Oxc](https://github.com/oxc-project/oxc) team for the excellent Rust infrastructure
- The [Angular](https://github.com/angular/angular) team for the original compiler architecture
