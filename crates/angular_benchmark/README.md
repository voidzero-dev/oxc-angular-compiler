# Benchmarks

Times each entry point of `oxc_angular_compiler` separately, over real
projects, the published Angular packages, and generated inputs. Everything is
read into memory before the clock starts, except the other project files that
`resolve_imported_values` and `cross_file_elision` read.

```bash
cargo build --release -p oxc_angular_benchmark
BENCH=target/release/oxc_angular_benchmark

# CPU time and allocations of each entry point
$BENCH --project ~/src/bitwarden/clients --packages node_modules/.pnpm

# The same inputs on 4 threads (wall clock)
$BENCH --project ~/src/bitwarden/clients --threads 4

# Generated inputs of growing size: how the time grows with each
$BENCH --scale
```

`--project` takes the components, directives, pipes, services and NgModules of
a project with the templates and styles they name (Sass is passed as written,
as if it were CSS), and its stylesheets. `--packages` takes the FESM bundles
and typings of the Angular packages below a `node_modules` or a pnpm store.
`--filter`, `--file` and `--sample` pick from them, and `--slowest 20` names the
inputs that take longest.

## Entry points

| Name                           | What runs                                                         |
| ------------------------------ | ----------------------------------------------------------------- |
| `transform`                    | `transform_angular_file` on its own                               |
| `transform+...`                | with one more option each                                         |
| `vite-build`, `vite-serve`     | with the options the Vite plugin passes for a build and for `dev` |
| `vite-build+shared-modules`    | the same, with one `ModuleCache` for all files, as the plugin has |
| `library-build+shared-modules` | partial compilation with class metadata, as for a library         |
| `extract-urls`                 | `extract_component_resource_urls`                                 |
| `hmr-fingerprint`              | the fingerprint of the code outside components                    |
| `hmr-update`                   | the update module of a component's template                       |
| `hmr-update+shared-modules`    | the same, with one `ModuleCache` that drops each edited file      |
| `styles`                       | style encapsulation: as written, minified, and for older browsers |
| `link`, `optimize`             | the linker and the build optimizer over FESM bundles              |
| `dts-inject`                   | the `.d.ts` declarations                                          |

## Comparing two versions

The time of a run depends on what else the machine does. Instruction counts do
not. `--once` runs the chosen benchmarks once, inside `measured_region`:

```bash
valgrind --tool=callgrind --collect-atstart=no --toggle-collect=measured_region \
  $BENCH --once --project ~/src/bitwarden/clients --sample 50 --filter vite-build
```

`--snapshot FILE` writes a hash of every output, generated inputs included. A
change that only makes the compiler faster leaves the file as it was:

```bash
$OLD --project ~/src/bitwarden/clients --packages node_modules/.pnpm --snapshot old.txt
$NEW --project ~/src/bitwarden/clients --packages node_modules/.pnpm --snapshot new.txt
diff old.txt new.txt
```

## The Vite plugin

`napi/angular-compiler/benchmarks/plugin/benchmark.ts` times the transform
hooks of the plugin on the same projects, through the native binding: files in
parallel on the thread pool, and what stays on the main thread. Run it from
`napi/angular-compiler`:

```bash
pnpm exec oxnode benchmarks/plugin/benchmark.ts ~/src/bitwarden/clients
pnpm exec oxnode benchmarks/plugin/benchmark.ts ~/src/bitwarden/clients --serve
```
