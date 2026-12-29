//! Type checking of a project as `ngc --noEmit` does it.
//!
//! For a process that does nothing else: a panic of the type checker ends the process, and what
//! tsrs reserves and starts stays until the process ends. None of that is there before the first
//! call of something in this file: tsrs has no code that runs when the binding is loaded.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::IndexMap;
use napi::{Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;

use oxc_angular_typecheck::command_line::CommandLine;
use oxc_angular_typecheck::config::Config;
use oxc_angular_typecheck::diagnostic::{Category, Diagnostic, Location, MessageChain, code_text};
use oxc_angular_typecheck::driver::{Changes, Compiled, DriverOptions, NgProgram};
use oxc_angular_typecheck::format::{
    FormatHost, exit_code, format_diagnostics_with_color_and_context,
};
use oxc_angular_typecheck::overlay::is_absolute;
use oxc_angular_typecheck::{Overlay, limits};

use crate::AngularVersion;

/// What to type check, and how.
#[derive(Default)]
#[napi(object)]
pub struct TypeCheckOptions {
    /// The path of the tsconfig, or of its directory. Default: that of `--project` in `args`, or
    /// `tsconfig.json` in the current directory.
    pub tsconfig: Option<String>,
    /// Arguments as `ngc` takes them, such as `['--strict', 'false']`. Options of TypeScript in
    /// them win over those of the tsconfig.
    pub args: Option<Vec<String>>,
    /// The directory that relative paths start at. Default: that of the process.
    pub current_directory: Option<String>,
    /// Check as this version of Angular does. Default: the newest. `_angularCoreVersion` in the
    /// `angularCompilerOptions` of the tsconfig wins over it.
    pub angular_version: Option<AngularVersion>,
    /// How many type checkers work at the same time. Default: that of `--checkers` in `args`, or
    /// 4 (on a machine with fewer cores, as many as there are).
    pub checkers: Option<u32>,
    /// Texts to use instead of those on the disk, by the absolute path of the file.
    pub files: Option<IndexMap<String, String>>,
    /// The `fileReplacements` of the Angular CLI: absolute paths of files by those of the ones that
    /// they replace. An import that leads to the one leads to the other. A file that is replaced is
    /// still checked if the tsconfig has it.
    pub file_replacements: Option<IndexMap<String, String>>,
    /// Whether templates are compiled in the browser. Then there are only the errors of TypeScript, as
    /// in the Angular CLI with `aot: false`. Default: `false`.
    pub jit: Option<bool>,
}

/// What changed since the last check. All paths are absolute.
#[napi(object)]
pub struct TypeCheckChanges {
    /// Files that were changed, added or removed: sources, templates, styles, tsconfigs. They are as
    /// they are on the disk from now on, also if they had a text in memory before. It does no harm
    /// to name one that has not changed, or that has nothing to do with the project.
    pub changed: Option<Vec<String>>,
    /// Texts to use instead of those on the disk.
    pub files: Option<IndexMap<String, String>>,
    /// Whether there are changes that nobody knows of, as when a watcher has lost events. The next
    /// check looks at all files then. Default: `false`.
    pub is_incomplete: Option<bool>,
}

/// What a check returns.
#[derive(Default)]
#[napi(object)]
pub struct TypeCheckOutput {
    /// Whether to return the diagnostics as data. Default: `true`.
    pub diagnostics: Option<bool>,
    /// Whether to return the text that `ngc` prints: `'color'` as `ngc` does it, `'plain'` without
    /// the colors. Default: no text.
    #[napi(ts_type = "'color' | 'plain'")]
    pub text: Option<String>,
    /// Whether to return the files that the result depends on. Default: `true`.
    pub files: Option<bool>,
}

/// What is wrong with a project.
#[napi(object)]
pub struct TypeCheckResult {
    /// In the order in which `ngc` prints them. Empty if they were not asked for.
    pub diagnostics: Vec<TypeCheckDiagnostic>,
    /// The text that `ngc` prints. Empty if there is nothing to report, or it was not asked for.
    pub text: String,
    /// Whether the arguments and the tsconfig could be read. If not, nothing else was checked.
    pub is_configured: bool,
    /// How many errors there are.
    pub error_count: u32,
    /// How many warnings there are.
    pub warning_count: u32,
    /// The exit code of `ngc`: 0 without errors, 1 with errors, 2 if the compiler itself failed.
    pub exit_code: i32,
    /// The files that the result depends on: tsconfigs, sources, templates, styles, and each
    /// `package.json` that says what kind of module a source is. Empty if they were not asked for.
    ///
    /// All of them are there, and their absolute paths are those that diagnostics have. The libraries
    /// of TypeScript are left out, and so is `node_modules`, but for packages of the workspace, which
    /// have their real paths.
    ///
    /// If the tsconfig could not be read, these are the tsconfigs, and the files of the last check that
    /// could read it.
    pub files: Vec<String>,
}

/// An error or a warning.
#[napi(object)]
pub struct TypeCheckDiagnostic {
    /// The code as `ngc` prints it: `TS2322`, `NG8001`.
    pub code: String,
    #[napi(ts_type = "'warning' | 'error' | 'suggestion' | 'message'")]
    pub category: String,
    /// The message, with a line for each message that explains it.
    pub message: String,
    /// The messages that explain it, which are in `message` too.
    pub details: Vec<TypeCheckMessage>,
    /// Where it is; an error of the configuration is nowhere.
    pub location: Option<TypeCheckLocation>,
    pub related_information: Vec<TypeCheckRelatedInformation>,
}

/// A message of a diagnostic, and the messages that explain it.
#[napi(object)]
pub struct TypeCheckMessage {
    pub text: String,
    pub details: Vec<TypeCheckMessage>,
}

/// Another place that explains a diagnostic.
#[napi(object)]
pub struct TypeCheckRelatedInformation {
    pub message: String,
    pub location: Option<TypeCheckLocation>,
}

/// A place in a file.
#[napi(object)]
pub struct TypeCheckLocation {
    /// The path of the source file, or of the template if it is a file of its own. For a template
    /// that is neither in the decorator nor a file, it is as `ngc` prints it:
    /// `/app/main.ts (App template)`.
    pub file: String,
    /// Where it starts, in UTF-16 units, as an index of a JavaScript string.
    pub start: u32,
    /// Where it ends.
    pub end: u32,
    /// The line of `start`. The first one is 1.
    pub line: u32,
    /// The column of `start` in UTF-16 units. The first one is 1.
    pub column: u32,
}

impl From<&Location> for TypeCheckLocation {
    fn from(location: &Location) -> Self {
        let (line, column) = location.file.line_and_character(location.start);
        Self {
            file: location.file.name.clone(),
            start: location.start,
            end: location.start + location.length,
            line: line + 1,
            column: column + 1,
        }
    }
}

impl From<&MessageChain> for TypeCheckMessage {
    fn from(message: &MessageChain) -> Self {
        Self {
            text: message.text.clone(),
            details: message.next.iter().map(TypeCheckMessage::from).collect(),
        }
    }
}

impl From<&Diagnostic> for TypeCheckDiagnostic {
    fn from(diagnostic: &Diagnostic) -> Self {
        let related = diagnostic.related.iter().map(|related| TypeCheckRelatedInformation {
            message: related.message.flatten("\n"),
            location: related.location.as_ref().map(TypeCheckLocation::from),
        });
        Self {
            code: code_text(diagnostic.code),
            category: diagnostic.category.name().to_string(),
            message: diagnostic.message.flatten("\n"),
            details: diagnostic.message.next.iter().map(TypeCheckMessage::from).collect(),
            location: diagnostic.location.as_ref().map(TypeCheckLocation::from),
            related_information: related.collect(),
        }
    }
}

impl TypeCheckResult {
    fn new(
        diagnostics: &[Diagnostic],
        host: &FormatHost,
        files: impl FnOnce() -> Vec<String>,
        output: &TypeCheckOutput,
    ) -> Self {
        let count = |category| {
            let diagnostics = diagnostics.iter().filter(|it| it.category == category);
            u32::try_from(diagnostics.count()).unwrap_or(u32::MAX)
        };
        let text = || format_diagnostics_with_color_and_context(diagnostics, host);
        Self {
            is_configured: true,
            error_count: count(Category::Error),
            warning_count: count(Category::Warning),
            exit_code: exit_code(diagnostics),
            text: match output.text.as_deref() {
                Some("color") => text(),
                Some("plain") => without_colors(&text()),
                _ => String::new(),
            },
            diagnostics: if output.diagnostics == Some(false) {
                Vec::new()
            } else {
                diagnostics.iter().map(TypeCheckDiagnostic::from).collect()
            },
            files: if output.files == Some(false) { Vec::new() } else { files() },
        }
    }
}

/// Removes the escape sequences for colors: `ESC [ digits m`.
fn without_colors(text: &str) -> String {
    let mut parts = text.split("\x1b[");
    let mut plain = String::with_capacity(text.len());
    plain.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let rest = part.trim_start_matches(|character: char| character.is_ascii_digit());
        match rest.strip_prefix('m') {
            Some(rest) => plain.push_str(rest),
            // Something in a source.
            None => plain.extend(["\x1b[", part]),
        }
    }
    plain
}

/// What a [`TypeChecker`] was made with.
struct Settings {
    tsconfig: Option<String>,
    arguments: Vec<String>,
    current_directory: String,
    checkers: Option<usize>,
    angular_version: Option<oxc_angular_compiler::AngularVersion>,
    file_replacements: Vec<(String, String)>,
    is_jit: bool,
}

/// The project as it was at the last check.
#[derive(Default)]
struct Project {
    /// The texts in memory, in front of the disk; there after the first check.
    files: Option<Arc<Overlay>>,
    /// Not there as long as the arguments or the tsconfig could not be read.
    program: Option<NgProgram>,
}

impl Project {
    fn check(
        &mut self,
        settings: &Settings,
        changes: Changes,
        output: &TypeCheckOutput,
    ) -> TypeCheckResult {
        let program = match self.program.take() {
            Some(program)
                if changes.files.is_empty()
                    && changes.texts.is_empty()
                    && !changes.is_incomplete =>
            {
                program
            }
            Some(program) => program.update(&changes),
            None => {
                let files = self.files.get_or_insert_with(Overlay::on_disk);
                for (path, text) in changes.texts {
                    match text {
                        Some(text) => files.set(&path, text),
                        None => files.remove(&path),
                    };
                }
                match settings.open(files) {
                    Ok(program) => program,
                    Err(Unreadable { errors, files }) => {
                        let host = FormatHost::without_options(settings.current_directory.as_str());
                        let result = TypeCheckResult::new(&errors, &host, || files, output);
                        return TypeCheckResult { is_configured: false, ..result };
                    }
                }
            }
        };
        let program = self.program.insert(program);
        let Compiled { diagnostics, format_host } = program.compile();
        TypeCheckResult {
            is_configured: program.config_errors().is_empty(),
            ..TypeCheckResult::new(&diagnostics, &format_host, || program.used_files(), output)
        }
    }
}

/// What is wrong with the arguments or the tsconfig.
struct Unreadable {
    errors: Vec<Diagnostic>,
    /// The files that this was read from.
    files: Vec<String>,
}

impl From<Vec<Diagnostic>> for Unreadable {
    fn from(errors: Vec<Diagnostic>) -> Self {
        Self { errors, files: Vec::new() }
    }
}

impl Settings {
    /// `readCommandLineAndConfiguration` and the first program.
    fn open(&self, files: &Arc<Overlay>) -> Result<NgProgram, Unreadable> {
        check_limits(self.checkers, &self.arguments).map_err(|error| vec![error])?;
        let current_directory = self.current_directory.as_str();
        let CommandLine { project, options: command_line, errors } =
            CommandLine::parse(&self.arguments, current_directory, files);
        if !errors.is_empty() {
            return Err(errors.into());
        }
        let project = self.tsconfig.as_ref().unwrap_or(&project);
        let config = Config::read(project, current_directory, Some(&command_line), files);
        if !config.errors.is_empty() {
            return Err(Unreadable { files: config.used_files(), errors: config.errors });
        }
        let checkers = command_line.checkers.and_then(|count| usize::try_from(count).ok());
        let options = DriverOptions {
            checkers: self.checkers.or(checkers),
            angular_version: self.angular_version,
            file_replacements: self.file_replacements.clone(),
            is_jit: self.is_jit,
            command_line,
            ..DriverOptions::default()
        };
        Ok(NgProgram::open(config, files, options))
    }
}

/// A lock that a panic does not make useless: in a build that unwinds, the next check starts with
/// what there is.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Shared {
    settings: Settings,
    /// What no check has seen yet.
    changes: Mutex<Changes>,
    /// Locked during a check.
    project: Mutex<Project>,
}

/// Type checks a project, and again after changes, as `ngc --noEmit` does.
///
/// Use one per process, and a process for nothing else: an error in the type checker ends the
/// process, and it keeps memory and threads until the process ends. Nothing of that happens before
/// the first check.
#[napi]
pub struct TypeChecker(Arc<Shared>);

pub struct CheckTask {
    shared: Arc<Shared>,
    output: TypeCheckOutput,
}

#[napi]
impl Task for CheckTask {
    type Output = TypeCheckResult;
    type JsValue = TypeCheckResult;

    fn compute(&mut self) -> napi::Result<Self::Output> {
        let Shared { settings, changes, project } = &*self.shared;
        let mut project = lock(project);
        // Not before the other check is done: each change is for one check.
        let changes = std::mem::take(&mut *lock(changes));
        Ok(project.check(settings, changes, &self.output))
    }

    fn resolve(&mut self, _: napi::Env, result: Self::Output) -> napi::Result<Self::JsValue> {
        Ok(result)
    }
}

#[napi]
impl TypeChecker {
    /// Remembers what to check. Nothing is read before the first check. Throws if a path of `files`
    /// or `fileReplacements` is not absolute.
    #[napi(constructor)]
    pub fn new(options: Option<TypeCheckOptions>) -> napi::Result<Self> {
        let options = options.unwrap_or_default();
        let replacements = options.file_replacements.into_iter().flatten();
        let replacements = replacements.map(|(from, to)| Ok((absolute(from)?, absolute(to)?)));
        let settings = Settings {
            tsconfig: options.tsconfig,
            arguments: options.args.unwrap_or_default(),
            current_directory: options
                .current_directory
                .map_or_else(current_directory, with_slashes),
            checkers: options.checkers.map(|count| count as usize),
            angular_version: options.angular_version.map(Into::into),
            file_replacements: replacements.collect::<napi::Result<_>>()?,
            is_jit: options.jit == Some(true),
        };
        let changes = Changes { texts: texts(options.files)?, ..Changes::default() };
        let changes = Mutex::new(changes);
        Ok(Self(Arc::new(Shared { settings, changes, project: Mutex::default() })))
    }

    /// Says what changed. The next check sees it; one that is running does not. Throws if a path is
    /// not absolute.
    #[napi]
    pub fn update(&self, changes: TypeCheckChanges) -> napi::Result<()> {
        let TypeCheckChanges { changed, files, is_incomplete } = changes;
        let changed: Vec<String> =
            changed.into_iter().flatten().map(absolute).collect::<napi::Result<_>>()?;
        let texts = texts(files)?;
        let mut changes = lock(&self.0.changes);
        changes.is_incomplete |= is_incomplete == Some(true);
        for path in changed {
            // What was in memory does not count any longer.
            changes.texts.push((path.clone(), None));
            changes.files.push(path);
        }
        changes.texts.extend(texts);
        Ok(())
    }

    /// Checks the project on another thread. Checks run one after the other.
    #[napi]
    pub fn check(&self, output: Option<TypeCheckOutput>) -> AsyncTask<CheckTask> {
        let shared = Arc::clone(&self.0);
        AsyncTask::new(CheckTask { shared, output: output.unwrap_or_default() })
    }
}

/// Texts that are not on the disk, in their order: of two names for one file, the last text counts.
fn texts(files: Option<IndexMap<String, String>>) -> napi::Result<Vec<(String, Option<Arc<str>>)>> {
    let texts = files.into_iter().flatten();
    texts.map(|(path, text)| Ok((absolute(path)?, Some(text.into())))).collect()
}

/// The path of a file, as TypeScript writes it. It has no idea what a relative one means here.
fn absolute(path: String) -> napi::Result<String> {
    let absolute = with_slashes(path);
    if is_absolute(&absolute) {
        Ok(absolute)
    } else {
        Err(napi::Error::from_reason(format!("The path {absolute:?} is not absolute.")))
    }
}

/// Whether the system gives the type checker what it needs. The arguments cannot be read before.
fn check_limits(checkers: Option<usize>, arguments: &[String]) -> Result<(), Diagnostic> {
    let is_option = |argument: &&String| argument.eq_ignore_ascii_case("--checkers");
    let mut rest = arguments.iter().skip_while(|argument| !is_option(argument)).skip(1);
    let checkers = checkers.or_else(|| rest.next()?.parse().ok());
    limits::check_limits(checkers.map(|count| count.max(1)))
}

/// The path as TypeScript writes it.
fn with_slashes(path: String) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path }
}

fn current_directory() -> String {
    with_slashes(std::env::current_dir().unwrap_or_default().to_string_lossy().into_owned())
}

/// The path of the tsconfig that is checked with these options. There may be no such file.
#[napi]
pub fn type_check_project(options: TypeCheckOptions) -> String {
    let directory = options.current_directory.map_or_else(current_directory, with_slashes);
    let checkers = options.checkers.map(|count| count as usize);
    let arguments = options.args.unwrap_or_default();
    if check_limits(checkers, &arguments).is_err() {
        // Nothing can be read. The check says why.
        return format!("{directory}/tsconfig.json");
    }
    let arguments = match options.tsconfig {
        Some(tsconfig) => vec!["--project".to_string(), tsconfig],
        None => arguments,
    };
    let files = Overlay::on_disk();
    CommandLine::parse(&arguments, &directory, &files).tsconfig(&files)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::without_colors;

    #[test]
    fn removes_colors() {
        let text = "\x1b[96ma.ts\x1b[0m:\x1b[93m1\x1b[0m - \x1b[91merror\x1b[0m \x1b[ \x1b[7";
        assert_eq!(without_colors(text), "a.ts:1 - error \x1b[ \x1b[7");
        assert_eq!(without_colors("plain"), "plain");
    }

    /// `add-licenses.ts` puts the copies into the npm packages with the binding.
    #[test]
    fn has_the_licenses_of_tsrs() {
        let package = Path::new(env!("CARGO_MANIFEST_DIR"));
        // Only the crates of this platform have to be there offline.
        let platform = "--filter-platform=host-tuple";
        let output = Command::new(env!("CARGO"))
            .args(["metadata", "--format-version=1", "--offline", "--locked", platform])
            .current_dir(package)
            .output()
            .unwrap();
        let metadata = String::from_utf8(output.stdout).unwrap();
        let manifest = metadata
            .split(r#""manifest_path":""#)
            .filter_map(|rest| rest.split('"').next())
            .map(|path| path.replace(r"\\", "/"))
            .find(|path| path.contains("/tsrs_core-"))
            .unwrap();
        for file in ["LICENSE", "NOTICE"] {
            let original = Path::new(&manifest).with_file_name(file);
            // Git may check out the copy with other line ends.
            let read = |path| std::fs::read_to_string(path).unwrap().replace('\r', "");
            let is_same = read(original.clone()) == read(package.join("licenses/tsrs").join(file));
            assert!(is_same, "copy {} to licenses/tsrs", original.display());
        }
    }
}
