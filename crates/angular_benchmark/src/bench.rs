//! The entry points of the compiler, each as one benchmark over a corpus.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_compiler::browser::{BrowserTransformOptions, transform_for_browser};
use oxc_angular_compiler::styles::{StyleBrowsers, StyleTargets, finalize_component_style};
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, ComponentHmrUpdateInput, DtsInjectDeclaration, LinkOptions,
    ModuleCache, OptimizeOptions, TransformOptions, TransformResult, compile_component_hmr_update,
    component_hmr_fingerprint, extract_component_resource_urls, inject_dts_declarations_with_map,
    link_with_options, optimize, transform_angular_file,
};

use crate::corpus::Input;

/// Runs an entry point on one input and returns everything it gives back, as
/// text (for the snapshot).
type Run = Box<dyn Fn(&Input) -> Output + Send + Sync>;

/// One entry point with fixed options.
pub struct Bench {
    pub name: String,
    pub inputs: Arc<[Input]>,
    pub run: Run,
}

/// What a run gives back. Turned into text only for a snapshot, so that a
/// timed run does no work the caller of the entry point would not do.
pub enum Output {
    Text(String),
    Code(String, Option<String>),
    Transform(Box<TransformResult>),
}

impl Output {
    /// Everything the entry point returned, in a fixed order.
    pub fn snapshot(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Code(code, map) => format!("{code}\n--- map\n{}", map.unwrap_or_default()),
            Self::Transform(mut result) => {
                use std::fmt::Write as _;
                fn sorted<'m, V: std::fmt::Debug + 'm>(
                    map: impl IntoIterator<Item = (&'m String, &'m V)>,
                ) -> Vec<String> {
                    let mut entries: Vec<String> =
                        map.into_iter().map(|(key, value)| format!("{key}: {value:?}")).collect();
                    entries.sort_unstable();
                    entries
                }
                result.dependencies.sort_unstable();
                let mut text = std::mem::take(&mut result.code);
                write!(
                    text,
                    "\n--- map\n{}\n--- dependencies\n{:?}\n--- templates\n{:?}\n--- styles\n{:?}\n\
                     --- decorators\n{:?}\n--- fingerprint\n{:?}\n--- diagnostics\n{:?}\n--- links\n\
                     {:?}\n--- unprocessed styles\n{:?}\n--- count\n{}\n--- dts\n",
                    result.map.as_deref().unwrap_or_default(),
                    result.dependencies,
                    sorted(&result.template_updates),
                    sorted(&result.style_updates),
                    sorted(&result.component_decorators),
                    result.hmr_fingerprint,
                    result.diagnostics,
                    result.missing_link_urls,
                    result.unprocessed_styles,
                    result.component_count,
                )
                .expect("a String takes it");
                for declaration in &result.dts_declarations {
                    let mut imports: Vec<_> = declaration.namespace_imports.iter().collect();
                    imports.sort_unstable();
                    writeln!(
                        text,
                        "{} {imports:?}\n{}",
                        declaration.class_name, declaration.members
                    )
                    .expect("a String takes it");
                }
                text
            }
        }
    }
}

pub fn version() -> AngularVersion {
    AngularVersion::new(22, 3, 0)
}

/// The defaults of the library, with nothing optional turned on.
pub fn plain_options() -> TransformOptions {
    TransformOptions {
        emit_class_metadata: false,
        angular_version: Some(version()),
        ..TransformOptions::default()
    }
}

/// How the options of a benchmark depend on the file compiled.
type OptionsFor = Box<dyn Fn(&Input) -> TransformOptions + Send + Sync>;

fn same(options: TransformOptions) -> OptionsFor {
    Box::new(move |_| options.clone())
}

/// `options`, resolving modules from the file's directory with the project's
/// tsconfig.
fn cross_file(options: TransformOptions, tsconfig: Option<PathBuf>) -> OptionsFor {
    Box::new(move |input| TransformOptions {
        base_dir: std::path::Path::new(&input.path).parent().map(PathBuf::from),
        tsconfig_path: tsconfig.clone(),
        ..options.clone()
    })
}

/// The browsers of Vite's default `build.cssTarget`, `baseline-widely-available`.
fn style_targets() -> StyleTargets {
    let browsers = StyleBrowsers {
        chrome: Some(111 << 16),
        edge: Some(111 << 16),
        firefox: Some(114 << 16),
        safari: Some(16 << 16 | 4 << 8),
        ios_saf: Some(16 << 16 | 4 << 8),
        ..StyleBrowsers::default()
    };
    browsers.into()
}

/// The options the Vite plugin compiles a file with.
fn plugin_options(root: &std::path::Path, serve: bool) -> TransformOptions {
    TransformOptions {
        sourcemap: true,
        hmr: serve,
        hmr_template_code: false,
        minify_component_styles: !serve,
        component_style_targets: (!serve).then(style_targets),
        // The plugin asks for the inline styles, to preprocess them.
        processed_styles: Some(Vec::new()),
        emit_class_metadata: true,
        lazy_class_references: serve,
        resolve_imported_values: true,
        static_dependencies: !serve,
        root_dirs: Some(vec![root.to_string_lossy().into_owned()]),
        ..plain_options()
    }
}

pub fn transform_with(options: OptionsFor) -> Run {
    Box::new(move |input| {
        let options = options(input);
        Output::Transform(Box::new(transform_angular_file(
            &Allocator::default(),
            &input.path,
            &input.text,
            Some(&options),
            Some(&input.resources),
        )))
    })
}

/// The benchmarks of one project's TypeScript files.
pub fn project(label: &str, root: &std::path::Path, inputs: &Arc<[Input]>) -> Vec<Bench> {
    let tsconfig = Some(root.join("tsconfig.json")).filter(|file| file.is_file());
    let mut benches = Vec::new();
    let mut add = |name: &str, run: Run| {
        benches.push(Bench { name: format!("{name}/{label}"), inputs: Arc::clone(inputs), run });
    };
    add("transform", transform_with(same(plain_options())));
    add(
        "transform+class-metadata",
        transform_with(same(TransformOptions { emit_class_metadata: true, ..plain_options() })),
    );
    add(
        "transform+sourcemap",
        transform_with(same(TransformOptions { sourcemap: true, ..plain_options() })),
    );
    add(
        "transform+imported-values",
        transform_with(cross_file(
            TransformOptions { resolve_imported_values: true, ..plain_options() },
            tsconfig.clone(),
        )),
    );
    add(
        "transform+cross-file-elision",
        transform_with(cross_file(
            TransformOptions { cross_file_elision: true, ..plain_options() },
            tsconfig.clone(),
        )),
    );
    add(
        "transform+partial",
        transform_with(same(TransformOptions {
            compilation_mode: CompilationMode::Partial,
            ..plain_options()
        })),
    );
    add("transform+jit", transform_with(same(TransformOptions { jit: true, ..plain_options() })));
    add(
        "transform+jit+sourcemap",
        transform_with(same(TransformOptions { jit: true, sourcemap: true, ..plain_options() })),
    );
    add("vite-build", transform_with(cross_file(plugin_options(root, false), tsconfig.clone())));
    let modules = ModuleCache::default();
    add(
        "vite-build+shared-modules",
        transform_with(cross_file(
            TransformOptions { module_cache: Some(modules), ..plugin_options(root, false) },
            tsconfig.clone(),
        )),
    );
    add(
        "library-build+shared-modules",
        transform_with(cross_file(
            TransformOptions {
                compilation_mode: CompilationMode::Partial,
                emit_class_metadata: true,
                resolve_imported_values: true,
                module_cache: Some(ModuleCache::default()),
                ..plain_options()
            },
            tsconfig.clone(),
        )),
    );
    add("vite-serve", transform_with(cross_file(plugin_options(root, true), tsconfig.clone())));

    let options = cross_file(plugin_options(root, true), tsconfig.clone());
    add(
        "extract-urls",
        Box::new(move |input| {
            let options = options(input);
            let urls = extract_component_resource_urls(
                &Allocator::default(),
                &input.path,
                &input.text,
                Some(&options),
            );
            Output::Text(format!("{urls:?}"))
        }),
    );
    add(
        "hmr-fingerprint",
        Box::new(|input| {
            let names = class_names(&input.text);
            let result =
                component_hmr_fingerprint(&Allocator::default(), &input.path, &input.text, &names);
            Output::Text(format!("{} {:?}", result.fingerprint, result.components))
        }),
    );
    add("hmr-update", hmr_updates(cross_file(plugin_options(root, true), tsconfig.clone()), None));
    let modules = ModuleCache::default();
    add(
        "hmr-update+shared-modules",
        hmr_updates(
            cross_file(
                TransformOptions {
                    module_cache: Some(modules.clone()),
                    ..plugin_options(root, true)
                },
                tsconfig,
            ),
            Some(modules),
        ),
    );
    benches
}

/// The updates after an edit of each file, whose event drops the file from
/// `modules`. The dev server asks for one component at a time.
fn hmr_updates(
    options: impl Fn(&Input) -> TransformOptions + Send + Sync + 'static,
    modules: Option<ModuleCache>,
) -> Run {
    Box::new(move |input| {
        if !input.text.contains("@Component") {
            return Output::Text(String::new());
        }
        let options = options(input);
        if let Some(modules) = &modules {
            modules.evict(input.path.as_ref());
        }
        let mut text = String::new();
        for class_name in class_names(&input.text) {
            let mut update = compile_component_hmr_update(
                &Allocator::default(),
                &input.path,
                &input.text,
                &ComponentHmrUpdateInput { class_name, ..ComponentHmrUpdateInput::default() },
                Some(&options),
                Some(&input.resources),
            );
            // Escaping the long texts would take a tenth of the time.
            text.extend(update.module.take());
            text.push_str(&std::mem::take(&mut update.template_js));
            text.extend(update.styles.iter_mut().flatten().map(std::mem::take));
            writeln!(text, "{update:?}").expect("a String takes it");
        }
        Output::Text(text)
    })
}

/// The names after `class ` in `source`: enough to ask for HMR updates.
fn class_names(source: &str) -> Vec<&str> {
    let mut names: Vec<&str> = source
        .split("export class ")
        .skip(1)
        .filter_map(|rest| rest.split(|c: char| !c.is_alphanumeric() && c != '_').next())
        .filter(|name| !name.is_empty())
        .collect();
    names.dedup();
    names
}

/// The benchmarks of a project's stylesheets.
pub fn stylesheets(label: &str, inputs: &Arc<[Input]>) -> Vec<Bench> {
    [
        ("styles", false, None),
        ("styles+minify", true, None),
        ("styles+minify+targets", true, Some(style_targets())),
    ]
    .into_iter()
    .map(|(name, minify, targets)| Bench {
        name: format!("{name}/{label}"),
        inputs: Arc::clone(inputs),
        run: style_run(minify, targets),
    })
    .collect()
}

pub fn style_run(minify: bool, targets: Option<StyleTargets>) -> Run {
    Box::new(move |input| {
        Output::Text(finalize_component_style(
            &input.text,
            true,
            "_ngcontent-%COMP%",
            "_nghost-%COMP%",
            minify,
            targets,
            Some(version()),
        ))
    })
}

pub fn link_run(sourcemap: bool) -> Run {
    Box::new(move |input| {
        let result = link_with_options(
            &Allocator::default(),
            &input.text,
            &input.path,
            &LinkOptions { angular_version: Some(version()), sourcemap, ..LinkOptions::default() },
        );
        let mut code = result.code;
        for error in &result.errors {
            write!(code, "\n--- error {error:?}").expect("a String takes it");
        }
        Output::Code(code, result.map)
    })
}

/// With the options of the Vite plugin for a package without side effects.
pub fn optimize_run(sourcemap: bool) -> Run {
    Box::new(move |input| {
        let options = OptimizeOptions { sourcemap, ..OptimizeOptions::all() };
        let result = optimize(&Allocator::default(), &input.text, &input.path, options);
        Output::Code(result.code, result.map)
    })
}

/// The benchmarks of the published bundles.
pub fn packages(bundles: Vec<Input>, typings: Vec<Input>) -> Vec<Bench> {
    let partial: Arc<[Input]> = bundles
        .iter()
        .filter(|input| input.text.contains("ngDeclare"))
        .map(|input| Input::new(&*input.path, &*input.text))
        .collect();
    // The optimizer runs on what the linker gives.
    let linked: Arc<[Input]> = bundles
        .iter()
        .map(|input| {
            let options =
                LinkOptions { angular_version: Some(version()), ..LinkOptions::default() };
            let code = link_with_options(&Allocator::default(), &input.text, &input.path, &options);
            Input::new(&*input.path, code.code)
        })
        .collect();
    let bundles: Arc<[Input]> = bundles.into();
    let bench = |name: &str, inputs: &Arc<[Input]>, run: Run| Bench {
        name: format!("{name}/packages"),
        inputs: Arc::clone(inputs),
        run,
    };
    let browser: Run = Box::new(|input| {
        let result = transform_for_browser(
            &Allocator::default(),
            &input.text,
            &input.path,
            &BrowserTransformOptions { sourcemap: true, downlevel_async: true },
        );
        Output::Code(result.code, result.map)
    });
    vec![
        bench("link", &partial, link_run(false)),
        bench("link+sourcemap", &partial, link_run(true)),
        bench("optimize", &linked, optimize_run(false)),
        bench("optimize+sourcemap", &linked, optimize_run(true)),
        bench("browser", &bundles, browser),
        bench("dts-inject", &typings.into(), dts_run()),
    ]
}

/// Injects members into every class a declaration file declares.
pub fn dts_run() -> Run {
    Box::new(|input| {
        let declarations: Vec<DtsInjectDeclaration> = input
            .text
            .split("declare class ")
            .skip(1)
            .filter_map(|rest| rest.split(|c: char| !c.is_alphanumeric() && c != '_').next())
            .map(|name| DtsInjectDeclaration {
                class_name: name.to_string(),
                members: format!(
                    "static ɵfac: i0.ɵɵFactoryDeclaration<{name}, never>;\nstatic ɵdir: \
                     i0.ɵɵDirectiveDeclaration<{name}, \"[x]\", never, {{}}, {{}}, never, never, true, \
                     [{{ directive: typeof i1.Dep; inputs: {{}}; outputs: {{}}; }}]>;"
                ),
                namespace_imports: [("i0", "@angular/core"), ("i1", "./dep")]
                    .into_iter()
                    .map(|(alias, module)| (alias.to_string(), module.to_string()))
                    .collect(),
                source_file: Some("/src/a.ts".to_string()),
            })
            .collect();
        let result =
            inject_dts_declarations_with_map(&input.text, &declarations, Some("AAAA;AACA"));
        Output::Code(result.code, result.mappings)
    })
}
