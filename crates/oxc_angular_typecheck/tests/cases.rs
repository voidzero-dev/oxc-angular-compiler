//! Reads the golden files. In them, a field that is null, false or empty is left out.

use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::host::typescript_path;
use oxc_angular_tcb::type_check_block::DeclaredDirectives;
use oxc_angular_typecheck::check_file::{
    CheckFile, CheckedClass, FindingPlace, ParseError, RelatedMessage, TemplateFinding,
    TemplateMapping,
};
use oxc_angular_typecheck::diagnostic::{
    Category, Diagnostic, Location, MessageChain, RelatedInformation, code_text, ng_error_code,
};
use oxc_angular_typecheck::driver::{DriverOptions, NgProgram};
use oxc_angular_typecheck::extended::{CheckedTemplate, ExtendedTemplateChecker};
use oxc_angular_typecheck::format::{FormatHost, format_diagnostics_with_color_and_context};
use oxc_angular_typecheck::source_text::SourceText;
use oxc_angular_typecheck::{Config, Overlay, Session, template_semantics};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::Value;

use crate::support::golden;

/// The absolute path of a file or directory on the disk, without links, as TypeScript has it.
pub fn real_path(path: &Path) -> String {
    let path = path.canonicalize().unwrap();
    typescript_path(path.to_str().unwrap()).into_owned()
}

/// A golden file.
#[derive(Deserialize)]
pub struct File {
    count: usize,
    /// The version of Angular that was recorded, if not that of the submodule.
    pub angular: Option<String>,
    #[serde(default)]
    pub directives: Vec<golden::Directive>,
    #[serde(default)]
    pub texts: Vec<String>,
    pub cases: Vec<Case>,
}

/// A name, and the place of the text in [`File::texts`].
type TextOf = (String, usize);

/// A program, or a whole compilation.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Case {
    pub name: String,
    /// For a tsconfig: where it is.
    pub directory: String,
    /// The options of the program, as in a tsconfig.
    pub options: Value,
    /// The root files.
    pub roots: Vec<String>,
    /// The files, without those of `typings.json`.
    pub files: Vec<TextOf>,
    /// Whether the check files copy their sources, and not the sources the blocks.
    pub copies: bool,
    /// The check files, and the sources with blocks.
    pub shims: Vec<TextOf>,
    pub sources: Vec<Source>,
    /// What the type checker reports for the templates.
    pub template: Vec<Expected>,
    /// What the checks of a template's semantics report.
    pub semantics: Vec<Expected>,
    /// What the extended checks report with the options of the program.
    pub extended: Vec<Expected>,
    /// What some extended checks report with other options.
    pub runs: Vec<Run>,
    /// For a compilation: what the analysis of the classes reports.
    pub structural: Vec<Expected>,
    /// For a compilation: the error that ended the generation of the check files.
    pub fatal: Option<Expected>,
    /// For a compilation: what the rules for source files report.
    pub validation: Vec<Expected>,
    /// For a compilation: everything that is reported.
    pub all: Vec<Expected>,
    /// For a project: what each stage reports, also if one before it has errors.
    pub stages: Value,
    pub exit_code: Option<i32>,
    pub output: String,
}

/// A run of extended checks.
#[derive(Deserialize)]
pub struct Run {
    pub checks: Vec<String>,
    #[serde(default)]
    pub options: Value,
    #[serde(default)]
    pub diagnostics: Vec<Expected>,
}

/// A source file with a check file.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    pub file: String,
    pub shim: String,
    pub has_inlines: bool,
    pub genesis: Vec<Expected>,
    pub classes: Vec<Class>,
}

/// A class with a block.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Class {
    pub id: String,
    pub name: String,
    pub is_component: bool,
    pub is_standalone: bool,
    pub template: Option<Mapping>,
    pub host: bool,
    pub parse: Vec<Expected>,
    pub has_template: bool,
    /// What the binder got.
    pub target: Option<golden::Target>,
}

/// `SourceMapping`.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Mapping {
    pub r#type: String,
    pub node: (u32, u32),
    pub template: String,
    pub url: String,
}

/// A diagnostic.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Expected {
    /// The id of the class that it is for. The one that the analysis of a class reports for its
    /// template is empty.
    pub id: Option<String>,
    /// A number, or `NG8001`.
    pub code: Value,
    pub category: String,
    pub file: String,
    /// The start and the length.
    pub span: Option<(u32, u32)>,
    pub message: String,
    pub related: Vec<Expected>,
}

/// Reads a golden file of this crate.
pub fn read(name: &str) -> File {
    let path = golden::directory(env!("CARGO_MANIFEST_DIR"), "typecheck").join(name);
    let file: File = golden::read(&path);
    assert_eq!(file.cases.len(), file.count, "{name} was cut short");
    file
}

/// The files of packages, by name.
type Typings = FxHashMap<String, String>;

/// Reads the typings of packages, which `tools/oracle/main.cjs` wrote.
pub fn read_typings(path: &Path) -> Typings {
    let files: Vec<(String, String)> = golden::read(path);
    files.into_iter().collect()
}

/// The typings of the packages that the cases import.
fn typings() -> &'static Typings {
    static TYPINGS: OnceLock<Typings> = OnceLock::new();
    TYPINGS.get_or_init(|| {
        read_typings(
            &golden::directory(env!("CARGO_MANIFEST_DIR"), "typecheck").join("typings.json"),
        )
    })
}

impl File {
    fn text<'f>(&'f self, files: &[TextOf], name: &str) -> Option<&'f str> {
        files.iter().find(|(file, _)| file == name).map(|&(_, text)| self.texts[text].as_str())
    }
}

impl Case {
    /// Puts the files of the case into `programs`, and reads its configuration.
    pub fn config(&self, file: &File, programs: &mut Programs) -> Config {
        let overlay = &programs.overlay;
        for name in std::mem::take(&mut programs.files) {
            if let Some(typing) = programs.typings.get(&name) {
                overlay.set(&name, typing.as_str());
            } else if !self.files.iter().any(|(file, _)| *file == name) {
                overlay.remove(&name);
            }
        }
        for &(ref name, text) in &self.files {
            overlay.set(name, file.texts[text].as_str());
            programs.files.push(name.clone());
        }
        if !self.options.is_null() {
            let mut config = self.options.clone();
            config["files"] = self.roots.clone().into();
            overlay.set("/tsconfig.json", config.to_string());
        }
        let mut config = Config::read("/tsconfig.json", "/", None, overlay);
        config.set_angular_version(match &file.angular {
            Some(version) => AngularVersion::parse(version),
            None => submodule_version(),
        });
        config
    }

    /// Adds what the checks of templates find to the check files.
    pub fn check_templates(
        &self,
        file: &File,
        check_files: &mut [CheckFile],
        extended: &ExtendedTemplateChecker,
    ) {
        for (source, check_file) in self.sources.iter().zip(check_files) {
            source.check_templates(file, check_file, extended);
        }
    }

    /// The check files as they come from the generator.
    pub fn check_files(&self, file: &File) -> Vec<CheckFile> {
        self.sources.iter().map(|source| source.check_file(self, file)).collect()
    }
}

impl Source {
    fn check_file(&self, case: &Case, file: &File) -> CheckFile {
        let text = file.text(&case.files, &self.file).expect("every source is a file");
        let source = Arc::new(SourceText::new(self.file.as_str(), text));
        // One without a block has the text that ngtsc gives to every file at first.
        let shim = file.text(&case.shims, &self.shim).unwrap_or("export const MODULE = true;\n");
        let classes = self.classes.iter().map(|class| CheckedClass {
            id: class.id.clone(),
            name: class.name.clone(),
            template: class.template.as_ref().map(|mapping| mapping.build(&source, &class.name)),
            has_host_bindings: class.host,
            is_silent: false,
            parse_errors: class.parse.iter().map(Expected::parse_error).collect(),
        });
        let classes: Vec<CheckedClass> = classes.collect();
        let is_direct = |finding: &Expected| {
            let class = classes.iter().find(|class| Some(&class.id) == finding.id.as_ref());
            class.is_some_and(|class| matches!(class.template, Some(TemplateMapping::Direct)))
        };
        let finding = |finding: &Expected| {
            let place = match () {
                () if finding.id.is_none() => FindingPlace::Class,
                () if finding.file == source.name && !is_direct(finding) => {
                    FindingPlace::HostBindings
                }
                () => FindingPlace::Template,
            };
            finding.finding(&source, place)
        };
        let findings = self.genesis.iter().map(finding).collect();
        CheckFile {
            classes,
            source: Arc::clone(&source),
            path: self.shim.clone(),
            text: shim.to_string(),
            inline_source: file.text(&case.shims, &self.file).map(str::to_string),
            copied_source: case.copies && self.has_inlines,
            genesis: findings,
            semantics: Vec::new(),
            extended: Vec::new(),
        }
    }

    /// Adds what the checks of templates find to a check file.
    fn check_templates(
        &self,
        file: &File,
        check_file: &mut CheckFile,
        extended: &ExtendedTemplateChecker,
    ) {
        check_file.semantics.clear();
        check_file.extended.clear();
        for (class, checked) in self.classes.iter().zip(&check_file.classes) {
            let Some(target) = class.target.as_ref().filter(|_| class.has_template) else {
                continue;
            };
            let Some(template) = &target.template else { continue };
            // Without it, the class has no block, as inline code was not allowed.
            let Some(mapping) = &checked.template else { continue };
            // The text that the parser gets.
            let text = if template.literal {
                OffsetMap::of_literal(&template.text, template.start).unwrap().0
            } else {
                template.text.clone()
            };
            let source = &check_file.source;
            let template_file = match mapping {
                TemplateMapping::Direct => source,
                TemplateMapping::Indirect(template) | TemplateMapping::External(template) => {
                    &template.text
                }
            };
            let allocator = Allocator::default();
            target.with_bound(&file.directives, None, &allocator, |bound, offsets| {
                let template = CheckedTemplate {
                    id: &class.id,
                    is_standalone: class.is_standalone,
                    changes: extended.changes(),
                    nodes: bound.target.template.unwrap_or_default(),
                    bound,
                    declared: &DeclaredDirectives::default(),
                    text: &text,
                    offsets,
                    file: template_file,
                };
                let semantics =
                    template_semantics::get_diagnostics_for_component(&template, source);
                check_file.semantics.extend(semantics);
                check_file.extended.extend(extended.get_diagnostics_for_component(&template));
            });
        }
    }
}

impl Mapping {
    fn build(&self, source: &SourceText, class: &str) -> TemplateMapping {
        let (start, end) = self.node;
        let node = SourceRange { start, end };
        match self.r#type.as_str() {
            "direct" => TemplateMapping::Direct,
            "indirect" => TemplateMapping::indirect(
                source,
                class,
                self.template.as_str().into(),
                node,
                Changes::NEWEST,
            ),
            "external" => TemplateMapping::external(
                self.url.as_str(),
                self.template.as_str().into(),
                node,
                Changes::NEWEST,
            ),
            other => panic!("unknown mapping {other}"),
        }
    }
}

impl Expected {
    fn code_text(&self) -> String {
        match &self.code {
            Value::String(code) => code.clone(),
            code => format!("TS{code}"),
        }
    }

    fn range(&self) -> SourceRange {
        let (start, length) = self.span.expect("it is in a template");
        SourceRange { start, end: start + length }
    }

    fn parse_error(&self) -> ParseError {
        // The recording has the span that is reported, which is never empty.
        ParseError { span: self.range(), message: self.message.clone() }
    }

    /// A diagnostic that the generation of a block has reported, without what
    /// `makeTemplateDiagnostic` adds.
    fn finding(&self, source: &Arc<SourceText>, place: FindingPlace) -> TemplateFinding {
        let code = self.code.as_str().and_then(|code| code.strip_prefix("NG")?.parse().ok());
        let is_added = |related: &&Expected| related.message.contains(" occurs in the template");
        let related = self.related.iter().filter(|related| !is_added(related)).map(|related| {
            RelatedMessage {
                text: related.message.clone(),
                span: related.range(),
                file: (related.file != self.file).then(|| {
                    assert_eq!(related.file, source.name, "{}", self.message);
                    Arc::clone(source)
                }),
            }
        });
        TemplateFinding {
            id: self.id.clone().unwrap_or_default(),
            place,
            span: self.range(),
            category: self.category(),
            code: code.expect("a code of ngtsc"),
            message: with_documentation(&self.message),
            related: related.collect(),
        }
    }

    /// The diagnostic, with the texts of `files`.
    pub fn diagnostic(&self, files: &FxHashMap<String, Arc<SourceText>>) -> Diagnostic {
        let code = match &self.code {
            Value::String(code) => ng_error_code(code.strip_prefix("NG").unwrap().parse().unwrap()),
            code => code.as_i64().unwrap().try_into().unwrap(),
        };
        let location = self.span.map(|(start, length)| {
            let file = Arc::clone(files.get(&self.file).expect("a file of the case"));
            Location { file, start, length }
        });
        // The guides are added to all messages of a compilation.
        let related = self.related.iter().map(|related| RelatedInformation {
            code: related.code.as_i64().unwrap_or_default().try_into().unwrap(),
            category: related.category(),
            location: related.diagnostic(files).location,
            message: related.message.as_str().into(),
        });
        Diagnostic {
            location,
            related: related.collect(),
            type_check_id: self.id.clone(),
            ..Diagnostic::global(code, self.category(), with_documentation(&self.message))
        }
    }

    fn category(&self) -> Category {
        match self.category.as_str() {
            "Error" => Category::Error,
            "Warning" => Category::Warning,
            "Suggestion" => Category::Suggestion,
            "Message" => Category::Message,
            other => panic!("unknown category {other}"),
        }
    }

    /// The diagnostic on lines of its own.
    pub fn lines(&self) -> String {
        let mut text = String::new();
        self.write(&mut text, "");
        text
    }

    fn write(&self, out: &mut String, indent: &str) {
        write_diagnostic(
            out,
            indent,
            &self.category,
            &self.code_text(),
            &self.file,
            self.span,
            &self.message,
        );
        for related in &self.related {
            related.write(out, &format!("{indent}  - "));
        }
    }
}

fn write_diagnostic(
    out: &mut String,
    indent: &str,
    category: &str,
    code: &str,
    file: &str,
    span: Option<(u32, u32)>,
    message: &str,
) {
    write!(out, "{indent}{category} {code} at {file}").unwrap();
    if let Some((start, length)) = span {
        write!(out, ":{start}+{length}").unwrap();
    }
    writeln!(out, ": {message}").unwrap();
}

/// The diagnostic on lines of its own, as [`Expected::lines`] has them.
pub fn lines(diagnostic: &Diagnostic) -> String {
    fn write(
        out: &mut String,
        indent: &str,
        category: Category,
        code: i32,
        location: Option<&Location>,
        message: &MessageChain,
    ) {
        write_diagnostic(
            out,
            indent,
            match category {
                Category::Error => "Error",
                Category::Warning => "Warning",
                Category::Suggestion => "Suggestion",
                Category::Message => "Message",
            },
            &code_text(code),
            location.map_or("", |location| &location.file.name),
            location.map(|location| (location.start, location.length)),
            &message.flatten("\n"),
        );
    }
    let Diagnostic { code, category, location, message, related, .. } = diagnostic;
    let mut out = String::new();
    write(&mut out, "", *category, *code, location.as_ref(), message);
    for RelatedInformation { code, category, location, message } in related {
        write(&mut out, "  - ", *category, *code, location.as_ref(), message);
    }
    out
}

/// The version of the submodule, whose sources the oracle runs.
pub fn submodule_version() -> Option<AngularVersion> {
    AngularVersion::parse("22.3.0-next.4")
}

/// Small programs are checked faster by one checker.
pub fn one_checker() -> DriverOptions {
    DriverOptions {
        checkers: Some(1),
        angular_version: submodule_version(),
        ..DriverOptions::default()
    }
}

/// Makes the programs of cases one after another. They share the libraries.
pub struct Programs {
    overlay: Arc<Overlay>,
    typings: &'static Typings,
    options: DriverOptions,
    /// The files of the last case.
    files: Vec<String>,
    session: Option<Session>,
    compiled: Option<NgProgram>,
}

impl Programs {
    pub fn new() -> Self {
        Self::with(typings(), one_checker())
    }

    /// Programs with other packages, checked in another way.
    pub fn with(typings: &'static Typings, options: DriverOptions) -> Self {
        let overlay = Overlay::in_memory();
        for (name, text) in typings {
            overlay.set(name, text.as_str());
        }
        Self { overlay, typings, options, files: Vec::new(), session: None, compiled: None }
    }

    /// The program of a configuration that [`Case::config`] has read.
    pub fn open(&mut self, config: Config) -> &mut Session {
        match &mut self.session {
            Some(session) => session.reconfigure(config),
            session => *session = Some(Session::open(config, Arc::clone(&self.overlay), Some(1))),
        }
        self.session.as_mut().unwrap()
    }

    /// The program of a configuration with everything that is made of its files, where nothing
    /// comes from a recording.
    pub fn compile(&mut self, config: Config) -> &NgProgram {
        let compiled = match self.compiled.take() {
            Some(compiled) => compiled.reconfigure(config),
            None => NgProgram::open(config, &self.overlay, self.options.clone()),
        };
        self.compiled.insert(compiled)
    }

    /// Where the files are.
    pub fn overlay(&self) -> &Arc<Overlay> {
        &self.overlay
    }

    /// Makes a new session for the next program, after a panic in the last one.
    pub fn give_up(&mut self) {
        std::mem::forget((self.session.take(), self.compiled.take()));
    }
}

/// The submodule has no version, which the links of extended diagnostics have in a release.
pub fn with_documentation(text: &str) -> String {
    text.replace(
        "https://angular.dev/extended-diagnostics",
        "https://v22.angular.dev/extended-diagnostics",
    )
}

/// What is printed, with the line endings of the system that the recordings were made on. No case
/// asks for others with `newLine`.
pub fn printed(diagnostics: &[Diagnostic], host: &FormatHost) -> String {
    format_diagnostics_with_color_and_context(diagnostics, host).replace("\r\n", "\n")
}

/// Collects the cases that do not match, to show all of them.
#[derive(Default)]
pub struct Report {
    cases: usize,
    failures: Vec<String>,
}

impl Report {
    /// Compares the diagnostics of a case, and returns whether they are the same.
    pub fn compare<'e>(
        &mut self,
        name: &str,
        expected: impl IntoIterator<Item = &'e Expected>,
        actual: impl IntoIterator<Item = Diagnostic>,
    ) -> bool {
        let expected: String = expected.into_iter().map(Expected::lines).collect();
        let expected = with_documentation(&expected);
        let actual: String = actual.into_iter().map(|diagnostic| lines(&diagnostic)).collect();
        self.compare_text(name, &expected, &actual)
    }

    /// Compares something of a case, and returns whether it is the same.
    pub fn compare_text(&mut self, name: &str, expected: &str, actual: &str) -> bool {
        self.cases += 1;
        if expected != actual {
            let diff = similar::TextDiff::from_lines(expected, actual);
            let diff = diff.unified_diff().context_radius(20).to_string();
            self.failures.push(format!("### {name}\n{diff}"));
        }
        expected == actual
    }

    /// How many cases there were, and those that differ.
    pub fn differences(&self) -> (usize, &[String]) {
        (self.cases, &self.failures)
    }

    /// Fails if there are other differences than those of `tests/golden/<name>.diff`:
    /// what TypeScript 7 does in another way, and what this crate does on purpose. With `UPDATE_DIFFERENCES=1` in the environment, writes that file.
    pub fn finish(self, name: &str) {
        let Self { cases, failures } = self;
        let actual = failures.join("\n");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.diff"));
        if std::env::var_os("UPDATE_DIFFERENCES").is_some() {
            if failures.is_empty() {
                let _ = std::fs::remove_file(&path);
            } else {
                std::fs::write(&path, &actual).unwrap();
            }
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_default();
        if expected != actual {
            let diff = similar::TextDiff::from_lines(&expected, &actual);
            panic!(
                "{} of {cases} cases differ from ngtsc (- ngtsc, + ours), other ones than before:\n{}",
                failures.len(),
                diff.unified_diff().context_radius(4),
            );
        }
    }
}
