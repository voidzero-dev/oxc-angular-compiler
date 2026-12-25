//! Compares the check files that are made from the files of a project with those of ngtsc.
//!
//! The projects are the fixtures of `oxc_angular_project` and `golden/projects`. Others need recordings of
//! `main.cjs contexts project` in `$ORACLE_GOLDEN/contexts` and their directories in
//! `$ORACLE_PROJECTS`, by the same names.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use oxc_angular_project::host::{FileSystemHost, typescript_path};
use oxc_angular_project::ids::FileId;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::TypeCheckingConfig;
use oxc_angular_tcb::ngtsc::check_file::{BlockSource, TemplateMapping, TemplateParseError};
use oxc_angular_tcb::ngtsc::context::InliningMode;
use oxc_angular_tcb::ngtsc::project::{CheckFiles, CheckOptions, InlineOutput};

use crate::contexts::recording::{Call, Case, ContextFile, Mapping, Mode};
use crate::contexts::{DOC_PAGE_BASE_URL, describe_genesis, expected_genesis};
use crate::support::compare::Comparison;
use crate::support::golden;

/// The directories in `tests/golden/projects`.
const PROJECTS: [&str; 3] = ["deferred", "places", "transforms"];

/// Those of `oxc_angular_project`.
const FIXTURES: [&str; 11] = [
    "errors",
    "inheritance",
    "injection",
    "modules",
    "order",
    "references",
    "resources",
    "selectorless",
    "selectorless_errors",
    "standalone",
    "typings",
];

/// Classes with an error that `oxc_angular_compiler` finds: here, an import of `deferredImports` that
/// is also used elsewhere (8014).
const FAILED: [(&str, &str); 1] = [("project_standalone", "Deferred")];

/// A project and what ngtsc makes of it.
struct Recorded {
    name: String,
    /// The directory that the names of files are relative to, with a `/` at its end.
    root: String,
    tsconfig: PathBuf,
    /// The file of the recording, without its extension.
    golden: PathBuf,
}

fn projects() -> Vec<Recorded> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("it is in a directory");
    let (goldens, projects) = match std::env::var_os("ORACLE_GOLDEN") {
        None => {
            let goldens = crates.join("oxc_angular_tcb/tests/golden/contexts");
            let fixtures = crates.join("oxc_angular_project/tests/fixtures");
            let own = crates.join("oxc_angular_tcb/tests/golden/projects");
            let of = |root: &Path, name: &str| {
                (format!("project_{name}"), root.to_path_buf(), root.join(name))
            };
            let fixtures = FIXTURES.iter().map(|name| of(&fixtures, name));
            let own = PROJECTS.iter().map(|name| of(&own, name));
            (goldens, fixtures.chain(own).collect::<Vec<_>>())
        }
        Some(goldens) => {
            let projects = std::env::var_os("ORACLE_PROJECTS").map(PathBuf::from);
            let projects = projects.iter().flat_map(|projects| projects.read_dir().unwrap());
            let projects = projects.map(|entry| {
                let directory = entry.unwrap().path();
                let name = directory.file_name().unwrap().to_str().unwrap().to_string();
                (name, directory.clone(), directory)
            });
            (Path::new(&goldens).join("contexts"), projects.collect())
        }
    };
    let projects = projects.into_iter().map(|(name, root, directory)| {
        let root = root.canonicalize().unwrap_or_else(|e| panic!("{}: {e}", root.display()));
        Recorded {
            root: format!("{}/", typescript_path(root.to_str().unwrap())),
            tsconfig: directory.join("tsconfig.json"),
            golden: goldens.join(&name),
            name,
        }
    });
    projects.filter(|project| project.golden.with_extension("json").exists()).collect()
}

#[test]
fn check_files_of_projects_are_those_of_ngtsc() {
    let mut results = Results::default();
    for recorded in projects() {
        let recording: ContextFile = golden::read(&recorded.golden.with_extension("json"));
        let sources: Vec<_> =
            recording.sources.iter().map(|name| format!("{}{name}", recorded.root)).collect();
        let host = FileSystemHost::new(recorded.tsconfig.to_str(), &sources);
        let options = Options {
            enable_selectorless: recorded.name.starts_with("project_selectorless"),
            ..Options::default()
        };
        let project = Project::open(Box::new(host), options, &sources);
        let [case] = recording.cases.as_slice() else { panic!("a project is one case") };
        assert!(matches!(case.mode, Mode::Inline), "ngtsc edits the sources by default");
        compare(&recorded, case, &project, InliningMode::InlineOps, &mut results);

        // If no source is edited, there is also none to copy.
        let copied = format!("{}--copy.json", recorded.golden.display());
        let copied = Path::new(&copied);
        let copied = copied.exists().then(|| golden::read::<ContextFile>(copied));
        let case = copied.as_ref().map_or(case, |copied| &copied.cases[0]);
        compare(&recorded, case, &project, InliningMode::CopySourceToTcb, &mut results);
    }
    results.texts.finish("texts of the projects' check files and edited sources");
    results.genesis.finish("diagnostics of the projects' check files");
    results.blocks.finish("sources and parser errors of the projects' blocks");
}

/// Where the template of a class is, and the errors in it, as ngtsc has them.
fn expected_block(call: &Call, name: &str) -> String {
    let mut lines = format!("{name}, host {}", call.host.is_some());
    if let Some(Mapping { r#type, node, file }) = &call.mapping {
        write!(lines, ", {type}").unwrap();
        if let Some((start, end)) = node {
            write!(lines, " {start}..{end}").unwrap();
        }
        if let Some(file) = file {
            write!(lines, " {file}").unwrap();
        }
    }
    for (message, start, end) in &call.parse_errors {
        write!(lines, "\n{start}..{end} {message}").unwrap();
    }
    lines + "\n"
}

/// The same of ours.
fn describe_block(source: &BlockSource, name: &str, project: &Project) -> String {
    let mut lines = format!("{name}, host {}", source.has_host_bindings);
    match &source.template {
        None => {}
        Some(TemplateMapping::Direct) => lines.push_str(", direct"),
        Some(TemplateMapping::Indirect { node, .. }) => {
            write!(lines, ", indirect {}..{}", node.start, node.end).unwrap();
        }
        Some(TemplateMapping::External { file, node, .. }) => {
            let path = project.path(*file);
            write!(lines, ", external {}..{} {path}", node.start, node.end).unwrap();
        }
    }
    for TemplateParseError { span, message } in &source.parse_errors {
        write!(lines, "\n{}..{} {message}", span.start, span.end).unwrap();
    }
    lines + "\n"
}

#[derive(Default)]
struct Results {
    texts: Comparison,
    genesis: Comparison,
    blocks: Comparison,
}

fn compare(
    recorded: &Recorded,
    case: &Case,
    project: &Project,
    inlining: InliningMode,
    results: &mut Results,
) {
    let Results { texts, genesis, blocks } = results;
    let registry = Registry::new(project);
    let scopes = TypeCheckScopes::new(&registry);
    let classes = project.sources().iter().flat_map(|&file| project.classes(file));
    let failed = classes.filter(|class| {
        let name = &project.class(*class).name;
        FAILED.contains(&(&recorded.name, name))
    });
    let failed = failed.collect();
    let options = CheckOptions {
        config: &TypeCheckingConfig::from(case.config),
        inlining,
        type_check_host_bindings: true,
        doc_page_base_url: DOC_PAGE_BASE_URL,
        failed: Some(&failed),
    };
    let check_files = CheckFiles::new(&registry, &scopes, options);
    let made = match inlining {
        InliningMode::InlineOps => check_files.inline_all(project.sources()),
        _ => {
            InlineOutput { sources: Vec::new(), files: check_files.all(project.sources(), |_| ()) }
        }
    };

    let relative = |path: &str| {
        let path = path
            .rsplit_once("/node_modules/")
            .map_or(path.to_string(), |(_, path)| format!("node_modules/{path}"));
        path.replacen(&recorded.root, "", 1)
    };
    let file = format!("{}, {inlining:?}", recorded.name);
    let sources = made.sources.iter().map(|(id, text)| (relative(project.path(*id)), text));
    let sources = sources.collect::<Vec<_>>();
    let files = made.files.iter().filter_map(|made| made.check_file.as_ref());
    let files = files.map(|file| (relative(&file.path), &file.text));
    let updates: Vec<_> = sources.into_iter().chain(files).collect();
    let names = |updates: &mut dyn Iterator<Item = &str>| {
        updates.flat_map(|path| [path, "\n"]).collect::<String>()
    };
    let expected = names(&mut case.updates.iter().map(|(path, _)| path.as_str()));
    texts.case(&file, "the files", &expected, || {
        names(&mut updates.iter().map(|(path, _)| path.as_str()))
    });
    for (path, expected) in &case.updates {
        texts.case(&file, path, expected, || {
            let made = updates.iter().find(|(name, _)| name == path);
            made.map(|(_, text)| (*text).clone()).unwrap_or_default()
        });
    }
    let path_of = |file: FileId| project.path(file);
    genesis.case(&file, "diagnostics", &expected_genesis(case), || {
        let files = made.files.iter().filter_map(|made| {
            assert_eq!(made.bind_errors, []);
            let file = made.check_file.as_ref()?;
            assert_eq!(file.error, None);
            Some(format!("{}\n{}", file.path, describe_genesis(file, path_of)))
        });
        files.collect::<String>().replace(&recorded.root, "")
    });

    let calls = case.calls.iter().map(|call| expected_block(call, case.class_name(call.r#ref)));
    blocks.case(&file, "blocks", &calls.collect::<String>(), || {
        let files = made.files.iter().filter_map(|made| Some((made.check_file.as_ref()?, made)));
        let blocks = files.flat_map(|(file, made)| file.blocks.iter().zip(&made.sources));
        let blocks = blocks.map(|(block, source)| {
            describe_block(source, &project.class(block.class).name, project)
        });
        blocks.collect::<String>().replace(&recorded.root, "")
    });
}
