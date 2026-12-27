//! What TypeScript 5 and 6 say about the options of a tsconfig, where TypeScript 7 says something else:
//! about those that they no longer have, and those that they do not have yet.

use std::sync::Arc;

use tsrs_ast::{Node, is_array_literal_expression, is_object_literal_expression};
use tsrs_core::tspath::Path;
use tsrs_core::{CompilerOptions, P, get_spelling_suggestion_for_strings};
use tsrs_scanner::skip_trivia;
use tsrs_tsoptions::{
    CompilerOptionsValue, for_each_property_assignment, new_tsconfig_source_file_from_file_path,
};

use crate::config::{Object, cannot_read_file};
use crate::diagnostic::{Category, Diagnostic, Location, MessageChain};
use crate::library::TypeScriptVersion;
use crate::older_messages::use_message_of;
use crate::source_text::SourceText;

/// What TypeScript 5 and 6 say about a tsconfig and those that it extends, and 7 does not.
#[derive(Default)]
pub struct OwnParsing {
    /// Whether the tsconfig has `"extends": ""`. 7 reports it in those that are extended.
    pub has_empty_extends: bool,
    /// How many of the files have the target `ES3`, which 7 does not know.
    es3_targets: usize,
    /// Whether that is the target in the end.
    is_es3: bool,
    /// How many of the files have the module kind `None`, which 7 does not know.
    none_modules: usize,
    /// Whether that is the module kind in the end.
    pub is_module_none: bool,
    /// Each of [`REMOVED_OPTIONS`] in one of the files, with what is wrong with its value.
    removed: Vec<(&'static str, Option<Diagnostic>)>,
    /// Those that would do something, with the value that they have in the end.
    used: Vec<&'static str>,
    /// Each of [`NEW_OPTIONS`] and each value of a [`WordOption`] in one of the files, with the first
    /// version that knows it.
    newer: Vec<(Newer, TypeScriptVersion, Option<Location>)>,
    /// What the `paths` have in place of a text: the pattern, the value and its type. 7 leaves it out.
    wrong_paths: Vec<(String, String, &'static str)>,
}

/// A tsconfig that another one extends. The errors in it have a place, as ngc only reads the first
/// one as something without places.
pub struct ExtendedFile {
    root: Option<P<Node>>,
    text: Arc<SourceText>,
}

impl ExtendedFile {
    pub fn new(name: &str, path: Path, text: &str) -> Self {
        let file = new_tsconfig_source_file_from_file_path(name, path, text);
        let statements = file.source_file.as_node().statements();
        let root = statements.first().and_then(|statement| statement.expression());
        Self { root, text: Arc::new(SourceText::new(name, text)) }
    }

    fn option(&self, name: &str) -> Option<P<Node>> {
        let property = |object: Option<P<Node>>, name| {
            let object = object.filter(|&node| is_object_literal_expression(node))?;
            for_each_property_assignment(Some(object), name, Some, None)
        };
        property(property(self.root, "compilerOptions")?.initializer(), name)
    }

    fn place(&self, node: P<Node>) -> Option<Location> {
        let start = skip_trivia(&self.text.text, node.pos().source_offset()?);
        let end = node.end().source_offset()?;
        Some(Location::new(&self.text, self.text.utf16(start), self.text.utf16(end)))
    }

    fn name_of_option(&self, name: &str) -> Option<Location> {
        self.place(self.option(name)?.name()?)
    }

    /// The place of a value in a list, or of the only value.
    fn value_of_option(&self, name: &str, index: usize) -> Option<Location> {
        let value = self.option(name)?.initializer()?;
        if !is_array_literal_expression(value) {
            return self.place(value);
        }
        self.place(*value.elements().get(index)?)
    }
}

/// What another version of TypeScript may not know.
enum Newer {
    Option(&'static str),
    ValueOf(WordOption),
}

impl OwnParsing {
    /// Reads the options of a file before those of the files that it extends.
    pub fn read(&mut self, options: &Object, file: Option<&ExtendedFile>) {
        for (name, value) in options {
            if let Some(option) = RemovedOption::named(name) {
                let error = option.is_used(value).err().map(|error| Diagnostic {
                    location: file.and_then(|file| file.value_of_option(name, 0)),
                    ..error
                });
                self.removed.push((option.name, error));
            }
            if let Some(&(name, since)) = NEW_OPTIONS.iter().find(|(new, _)| new == name) {
                let place = file.and_then(|file| file.name_of_option(name));
                self.newer.push((Newer::Option(name), since, place));
            }
            if let Some(option) = WordOption::ALL.into_iter().find(|it| it.name() == name) {
                let values = match value {
                    CompilerOptionsValue::Array(values) if option == WordOption::Lib => values,
                    value => std::slice::from_ref(value),
                };
                self.newer.extend(values.iter().enumerate().filter_map(|(index, value)| {
                    let since = option.since(&value.as_str()?.to_lowercase());
                    // All versions know most of them.
                    let file = file.filter(|_| since > (5, 5));
                    let place = file.and_then(|file| file.value_of_option(name, index));
                    Some((Newer::ValueOf(option), since, place))
                }));
            }
        }
    }

    /// Puts the options of a file over those of the files that it extends.
    pub fn assign(&mut self, options: &Object) {
        if let Some(target) = options.get("target").and_then(CompilerOptionsValue::as_str) {
            self.is_es3 = target.eq_ignore_ascii_case("es3");
            self.es3_targets += usize::from(self.is_es3);
        }
        if let Some(module) = options.get("module").and_then(CompilerOptionsValue::as_str) {
            self.is_module_none = module.eq_ignore_ascii_case("none");
            self.none_modules += usize::from(self.is_module_none);
        }
        if let Some(paths) = options.get("paths") {
            let paths = paths.as_object().into_iter().flatten();
            let values = paths.filter_map(|(pattern, values)| match values {
                CompilerOptionsValue::Array(values) => {
                    Some(values.iter().map(move |it| (pattern, it)))
                }
                _ => None,
            });
            let wrong = values.flatten().filter_map(|(pattern, value)| {
                let ty = match value {
                    CompilerOptionsValue::String(_) => return None,
                    CompilerOptionsValue::Bool(_) => "boolean",
                    CompilerOptionsValue::Float(_) | CompilerOptionsValue::Int(_) => "number",
                    _ => "object",
                };
                Some((pattern.clone(), text_of(value), ty))
            });
            self.wrong_paths = wrong.collect();
        }
        for (name, value) in options {
            let Some(option) = RemovedOption::named(name) else { continue };
            self.used.retain(|used| *used != option.name);
            if option.is_used(value) == Ok(true) {
                self.used.push(option.name);
            }
        }
    }

    /// Makes the errors of TypeScript 7 about options and their values those of another version, which
    /// does not know all of them.
    pub fn follow(&self, version: TypeScriptVersion, errors: &mut Vec<Diagnostic>) {
        name_known_values(version, errors);
        for error in &mut *errors {
            use_message_of(version, error);
        }
        let unknown = self.newer.iter().filter(|(_, since, _)| version < *since);
        errors.extend(unknown.map(|(newer, _, location)| {
            let error = match newer {
                Newer::Option(name) => {
                    let text = format!("Unknown compiler option '{name}'.");
                    Diagnostic::global(5023, Category::Error, text)
                }
                Newer::ValueOf(option) => option.unknown_value(version),
            };
            Diagnostic { location: location.clone(), ..error }
        }));
    }

    /// What a version says about the [`REMOVED_OPTIONS`] that would do something, as errors of the
    /// program's options.
    pub fn removed_options(&self, version: TypeScriptVersion) -> Vec<Diagnostic> {
        let used = REMOVED_OPTIONS.iter().filter(|option| self.used.contains(&option.name));
        let used = used.map(|option| option.diagnostic(version));
        let es3 = "Option 'target=ES3' has been removed. Please remove it from your configuration.";
        let es3 = self.is_es3.then(|| Diagnostic::global(5108, Category::Error, es3));
        es3.into_iter().chain(used).collect()
    }

    /// The errors about `paths` with something else than texts. The patterns of `paths` that have
    /// nothing else get a text: TypeScript 7 would say that they are empty.
    pub fn wrong_paths(&self, options: &mut CompilerOptions) -> Vec<Diagnostic> {
        if self.wrong_paths.is_empty() {
            return Vec::new();
        }
        let mut paths = options.paths.as_deref().cloned().unwrap_or_default();
        for (pattern, ..) in &self.wrong_paths {
            if let Some(values) =
                paths.get_mut(pattern).filter(|it| it.as_ref().is_none_or(Vec::is_empty))
            {
                *values = Some(vec!["./".to_string()]);
            }
        }
        options.paths = Some(Arc::new(paths));
        let errors = self.wrong_paths.iter().map(|(pattern, value, ty)| {
            let text = format!("Substitution '{value}' for pattern '{pattern}' has incorrect type, expected 'string', got '{ty}'.");
            Diagnostic::global(5064, Category::Error, text)
        });
        errors.collect()
    }

    /// Puts it into the errors of TypeScript 7.
    pub fn apply(&mut self, errors: &mut Vec<Diagnostic>) {
        let removed = &mut self.removed;
        errors.retain_mut(|error| {
            if !matches!(error.code, 5023 | 5025) {
                return true;
            }
            let mut names = error.message.text.split('\'').skip(1).step_by(2);
            let Some(name) = names.next() else { return true };
            let Some(option) = RemovedOption::named(name) else {
                let names = names.chain(REMOVED_OPTIONS.iter().map(|option| option.name));
                if let Some(meant) = get_spelling_suggestion_for_strings(name, names) {
                    let text = format!("Unknown compiler option '{name}'. Did you mean '{meant}'?");
                    let location = error.location.take();
                    *error =
                        Diagnostic { location, ..Diagnostic::global(5025, Category::Error, text) };
                }
                return true;
            };
            let known = removed.iter().position(|(removed, _)| *removed == option.name);
            match known.and_then(|index| removed.remove(index).1) {
                Some(wrong_value) => {
                    *error = wrong_value;
                    true
                }
                None => false,
            }
        });

        for error in &mut *errors {
            // The host of ngc fails to read a file that is not there.
            let path = error.message.text.split('\'').nth(1);
            if let (5083, Some(path)) = (error.code, path) {
                *error = cannot_read_file(path);
            }
        }
        for (option, mut known) in
            [("'--target'", self.es3_targets), ("'--module'", self.none_modules)]
        {
            errors.retain(|error| {
                let is_known =
                    error.code == 6046 && error.message.text.contains(option) && known > 0;
                known -= usize::from(is_known);
                !is_known
            });
        }
        let empty = "Compiler option 'extends' cannot be given an empty string.";
        let empty = Diagnostic::global(18051, Category::Error, empty);
        errors.splice(..0, self.has_empty_extends.then_some(empty));
    }
}

/// What JavaScript makes of a value in a text. (TypeScript crashes for `null`.)
fn text_of(value: &CompilerOptionsValue) -> String {
    match value {
        CompilerOptionsValue::Bool(value) => value.to_string(),
        CompilerOptionsValue::Float(value) => tsrs_core::jsnum::Number(*value).to_string(),
        CompilerOptionsValue::Int(value) => value.to_string(),
        CompilerOptionsValue::String(value) => value.clone(),
        CompilerOptionsValue::Array(values) => {
            values.iter().map(text_of).collect::<Vec<_>>().join(",")
        }
        CompilerOptionsValue::Null => "null".to_string(),
        CompilerOptionsValue::NilArray => String::new(),
        _ => "[object Object]".to_string(),
    }
}

/// Names the values that a version knows in the errors about unknown values.
pub fn name_known_values(version: TypeScriptVersion, errors: &mut [Diagnostic]) {
    for error in errors {
        if let 6046 = error.code
            && let Some(option) = error.message.text.split('\'').nth(1)
            && let Some(option) = option.strip_prefix("--")
            && let Some(option) = WordOption::ALL.into_iter().find(|it| it.name() == option)
        {
            let location = error.location.take();
            *error = Diagnostic { location, ..option.unknown_value(version) };
        }
    }
}

/// An option that TypeScript 5.5 removed. It and TypeScript 6 still know its type, and that it has no
/// effect. TypeScript 7 does not know it at all (TS5023).
struct RemovedOption {
    name: &'static str,
    ty: RemovedType,
}

enum RemovedType {
    Boolean,
    String,
    /// The first one is the default.
    OneOf(&'static [&'static str]),
}

/// In the order of `verifyDeprecatedCompilerOptions`.
const REMOVED_OPTIONS: [RemovedOption; 9] = {
    const fn flag(name: &'static str) -> RemovedOption {
        RemovedOption { name, ty: RemovedType::Boolean }
    }
    [
        flag("noImplicitUseStrict"),
        flag("keyofStringsOnly"),
        flag("suppressExcessPropertyErrors"),
        flag("suppressImplicitAnyIndexErrors"),
        flag("noStrictGenericChecks"),
        RemovedOption { name: "charset", ty: RemovedType::String },
        RemovedOption { name: "out", ty: RemovedType::String },
        RemovedOption {
            name: "importsNotUsedAsValues",
            ty: RemovedType::OneOf(&["remove", "preserve", "error"]),
        },
        flag("preserveValueImports"),
    ]
};

impl RemovedOption {
    fn named(name: &str) -> Option<&'static Self> {
        REMOVED_OPTIONS.iter().find(|option| option.name == name)
    }

    /// Whether a value would do something, which is an error, or what is wrong with the value.
    fn is_used(&self, value: &CompilerOptionsValue) -> Result<bool, Diagnostic> {
        let Self { name, ty } = self;
        let wrong_type = |ty| {
            let text = format!("Compiler option '{name}' requires a value of type {ty}.");
            Err(Diagnostic::global(5024, Category::Error, text))
        };
        match (ty, value) {
            (_, CompilerOptionsValue::Null) => Ok(false),
            (RemovedType::Boolean, CompilerOptionsValue::Bool(value)) => Ok(*value),
            (RemovedType::Boolean, _) => wrong_type("boolean"),
            (RemovedType::String, CompilerOptionsValue::String(value)) => Ok(!value.is_empty()),
            (RemovedType::OneOf(names), CompilerOptionsValue::String(value)) => {
                let value = value.to_lowercase();
                let known = names.iter().position(|name| *name == value);
                known.map(|index| index > 0).ok_or_else(|| {
                    let names: Vec<_> = names.iter().map(|name| format!("'{name}'")).collect();
                    let names = names.join(", ");
                    let text = format!("Argument for '--{name}' option must be: {names}.");
                    Diagnostic::global(6046, Category::Error, text)
                })
            }
            (RemovedType::String | RemovedType::OneOf(_), _) => wrong_type("string"),
        }
    }

    fn diagnostic(&self, version: TypeScriptVersion) -> Diagnostic {
        let name = self.name;
        let text =
            format!("Option '{name}' has been removed. Please remove it from your configuration.");
        let instead = match name {
            "importsNotUsedAsValues" | "preserveValueImports" => Some("verbatimModuleSyntax"),
            "out" if version < (6, 0) => Some("outFile"),
            _ => None,
        };
        let next = instead.map(|instead| format!("Use '{instead}' instead.").into());
        let next = next.into_iter().collect();
        Diagnostic::global(5102, Category::Error, MessageChain { text, next })
    }
}

/// The options that not all versions of TypeScript since 5.5 know, with the first that does.
const NEW_OPTIONS: [(&str, TypeScriptVersion); 8] = [
    ("strictBuiltinIteratorReturn", (5, 6)),
    ("noUncheckedSideEffectImports", (5, 6)),
    ("rewriteRelativeImportExtensions", (5, 7)),
    ("erasableSyntaxOnly", (5, 8)),
    ("libReplacement", (5, 8)),
    ("stableTypeOrdering", (6, 0)),
    ("deduplicatePackages", (7, 0)),
    ("disableDynamicImportExtensionRewriting", (7, 0)),
];

/// An option that takes a word. Not all versions know the same ones.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WordOption {
    Target,
    Module,
    ModuleResolution,
    Lib,
    Jsx,
    NewLine,
    ModuleDetection,
}

/// For a value that no version knows.
const NEVER: TypeScriptVersion = (u32::MAX, 0);

impl WordOption {
    const ALL: [Self; 7] = [
        Self::Target,
        Self::Module,
        Self::ModuleResolution,
        Self::Lib,
        Self::Jsx,
        Self::NewLine,
        Self::ModuleDetection,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Module => "module",
            Self::ModuleResolution => "moduleResolution",
            Self::Lib => "lib",
            Self::Jsx => "jsx",
            Self::NewLine => "newLine",
            Self::ModuleDetection => "moduleDetection",
        }
    }

    /// The values of all versions, in the order of the error.
    fn values(self) -> &'static [&'static str] {
        match self {
            Self::Target => &[
                "es5", "es6", "es2015", "es2016", "es2017", "es2018", "es2019", "es2020", "es2021",
                "es2022", "es2023", "es2024", "es2025", "es2026", "esnext",
            ],
            Self::Module => &[
                "none", "commonjs", "amd", "system", "umd", "es6", "es2015", "es2020", "es2022",
                "esnext", "node16", "node18", "node20", "nodenext", "preserve",
            ],
            Self::ModuleResolution => &["node10", "classic", "node16", "nodenext", "bundler"],
            Self::Lib => &tsrs_tsoptions::LIBS,
            Self::Jsx => &["preserve", "react-native", "react-jsx", "react-jsxdev", "react"],
            Self::NewLine => &["crlf", "lf"],
            Self::ModuleDetection => &["auto", "legacy", "force"],
        }
    }

    /// The first version since 5.5 that has a value.
    fn since(self, value: &str) -> TypeScriptVersion {
        match (self, value) {
            // TypeScript 7 takes it for no value.
            (_, "") => NEVER,
            (Self::Module, "node18") => (5, 8),
            (Self::Module, "node20") => (5, 9),
            (Self::Module, _) => (5, 5),
            (_, "es2024" | "es2017.arraybuffer") => (5, 7),
            (_, "es2025" | "esnext.date" | "esnext.temporal" | "esnext.typedarrays") => (6, 0),
            (_, "es2026" | "esnext.modulesource") => (7, 0),
            (_, "esnext.iterator") => (5, 6),
            (_, "esnext.float16") => (5, 8),
            (_, "esnext.error" | "esnext.sharedmemory") => (5, 9),
            _ => match value.split_once('.') {
                Some((year @ ("es2024" | "es2025" | "es2026"), _)) => self.since(year),
                _ => (5, 5),
            },
        }
    }

    /// Whether a value is deprecated since TypeScript 6, whose error does not name it.
    fn is_deprecated(self, value: &str) -> bool {
        match self {
            Self::Target => value == "es5",
            Self::Module => matches!(value, "none" | "amd" | "system" | "umd"),
            Self::ModuleResolution => matches!(value, "node10" | "classic"),
            Self::Lib | Self::Jsx | Self::NewLine | Self::ModuleDetection => false,
        }
    }

    /// The error for a value that a version does not know.
    fn unknown_value(self, version: TypeScriptVersion) -> Diagnostic {
        let values = self.values().iter().filter(|value| {
            self.since(value) <= version && !(version >= (6, 0) && self.is_deprecated(value))
        });
        let mut values: Vec<_> = values.copied().collect();
        match self {
            Self::Jsx if version < (5, 9) => values[2..].rotate_right(1),
            Self::Lib if version < (7, 0) => {
                let order: &[_] = if version < (6, 0) { &NEXT_LIBS_OF_5 } else { &NEXT_LIBS_OF_6 };
                let place = |value: &str| {
                    let name = value.strip_prefix("esnext.")?;
                    order.iter().position(|known| *known == name)
                };
                // They are next to each other.
                if let Some(start) = values.iter().position(|value| place(value).is_some()) {
                    let next = values[start..].iter().take_while(|value| place(value).is_some());
                    let end = start + next.count();
                    values[start..end].sort_by_key(|value| place(value));
                }
                if version < (5, 7)
                    && let Some(next) = values.iter().position(|value| *value == "es2022.string")
                {
                    values.insert(next, "es2022.sharedmemory");
                }
            }
            _ => {}
        }
        let (name, values) = (self.name(), values.join("', '"));
        let text = format!("Argument for '--{name}' option must be: '{values}'.");
        Diagnostic::global(6046, Category::Error, text)
    }
}

/// The libraries `esnext.*` in the order of TypeScript 5, which TypeScript 6 and 7 have changed.
const NEXT_LIBS_OF_5: [&str; 17] = [
    "array",
    "collection",
    "symbol",
    "asynciterable",
    "intl",
    "disposable",
    "bigint",
    "string",
    "promise",
    "weakref",
    "decorators",
    "object",
    "regexp",
    "iterator",
    "float16",
    "error",
    "sharedmemory",
];

/// Those of TypeScript 6.
const NEXT_LIBS_OF_6: [&str; 20] = [
    "asynciterable",
    "symbol",
    "bigint",
    "weakref",
    "object",
    "regexp",
    "string",
    "float16",
    "iterator",
    "promise",
    "array",
    "collection",
    "date",
    "decorators",
    "disposable",
    "error",
    "intl",
    "sharedmemory",
    "temporal",
    "typedarrays",
];

#[cfg(test)]
mod tests {
    use super::WordOption;

    /// How many libraries each version of TypeScript names in its error.
    #[test]
    fn libraries_of_each_version() {
        let count = |version| {
            let text = WordOption::Lib.unknown_value(version).message.text;
            text.matches("', '").count() + 1
        };
        assert_eq!([(5, 5), (5, 6)].map(count), [85, 86]);
        assert_eq!([(5, 7), (5, 8), (5, 9), (6, 0)].map(count), [94, 95, 97, 107]);
        assert_eq!(count((7, 0)), tsrs_tsoptions::LIBS.len());
    }
}
