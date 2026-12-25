//! What TypeScript 5 and 6 say about the options of a tsconfig, where TypeScript 7 says something else:
//! about those that they no longer have, and those that they do not have yet.

use tsrs_tsoptions::CompilerOptionsValue;

use crate::config::{Object, cannot_read_file};
use crate::diagnostic::{Category, Diagnostic, MessageChain};
use crate::library::TypeScriptVersion;

/// What TypeScript 5 and 6 say about a tsconfig and those that it extends, and 7 does not.
#[derive(Default)]
pub struct OwnParsing {
    /// How many of the files have `"extends": ""`.
    pub empty_extends: usize,
    /// How many of the files have the target `ES3`, which 7 does not know.
    es3_targets: usize,
    /// Whether that is the target in the end.
    is_es3: bool,
    /// Each of [`REMOVED_OPTIONS`] in one of the files, with what is wrong with its value.
    removed: Vec<(&'static str, Option<Diagnostic>)>,
    /// Those that would do something, with the value that they have in the end.
    used: Vec<&'static str>,
    /// What TypeScript 5 and 6 say about these, as errors of the program's options.
    pub removed_options: Vec<Diagnostic>,
    /// Each of [`NEW_OPTIONS`] and each value of a [`GrowingOption`] in one of the files, with the first
    /// version that knows it.
    newer: Vec<(Newer, TypeScriptVersion)>,
}

/// What another version of TypeScript may not know.
enum Newer {
    Option(&'static str),
    ValueOf(GrowingOption),
}

impl OwnParsing {
    /// Reads the options of a file before those of the files that it extends.
    pub fn read(&mut self, options: &Object) {
        for (name, value) in options {
            if let Some(option) = RemovedOption::named(name) {
                self.removed.push((option.name, option.is_used(value).err()));
            }
            if let Some(&(name, since)) = NEW_OPTIONS.iter().find(|(new, _)| new == name) {
                self.newer.push((Newer::Option(name), since));
            }
            if let Some(option) = GrowingOption::ALL.into_iter().find(|it| it.name() == name) {
                let values = match value {
                    CompilerOptionsValue::Array(values) if option == GrowingOption::Lib => values,
                    value => std::slice::from_ref(value),
                };
                self.newer.extend(values.iter().filter_map(|value| {
                    let value = value.as_str()?.trim().to_lowercase();
                    Some((Newer::ValueOf(option), option.since(&value)))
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
        let unknown = self.newer.iter().filter(|(_, since)| version < *since);
        errors.extend(unknown.map(|(newer, _)| match newer {
            Newer::Option(name) => {
                let text = format!("Unknown compiler option '{name}'.");
                Diagnostic::global(5023, Category::Error, text)
            }
            Newer::ValueOf(option) => option.unknown_value(version),
        }));
    }

    /// Puts it into the errors of TypeScript 7.
    pub fn apply(&mut self, errors: &mut Vec<Diagnostic>) {
        let removed = &mut self.removed;
        errors.retain_mut(|error| {
            if !matches!(error.code, 5023 | 5025) {
                return true;
            }
            let name = error.message.text.split('\'').nth(1);
            let Some(option) = name.and_then(RemovedOption::named) else { return true };
            let known = removed.iter().position(|(removed, _)| *removed == option.name);
            match known.and_then(|index| removed.remove(index).1) {
                Some(wrong_value) => {
                    *error = wrong_value;
                    true
                }
                None => false,
            }
        });
        let used = REMOVED_OPTIONS.iter().filter(|option| self.used.contains(&option.name));
        self.removed_options = used.map(RemovedOption::diagnostic).collect();

        for error in &mut *errors {
            // The host of ngc fails to read a file that is not there.
            let path = error.message.text.split('\'').nth(1);
            if let (5083, Some(path)) = (error.code, path) {
                *error = cannot_read_file(path);
            }
        }
        let mut es3_targets = self.es3_targets;
        errors.retain(|error| {
            let is_target =
                error.code == 6046 && error.message.text.contains("'--target'") && es3_targets > 0;
            es3_targets -= usize::from(is_target);
            !is_target
        });
        if self.is_es3 {
            errors.push(Diagnostic::global(
                5108,
                Category::Error,
                "Option 'target=ES3' has been removed. Please remove it from your configuration.",
            ));
        }
        let empty = "Compiler option 'extends' cannot be given an empty string.";
        let empty = Diagnostic::global(18051, Category::Error, empty);
        errors.splice(..0, std::iter::repeat_n(empty, self.empty_extends));
    }
}

/// Names the values that a version knows in the errors about unknown values.
pub fn name_known_values(version: TypeScriptVersion, errors: &mut [Diagnostic]) {
    for error in errors {
        if let 6046 = error.code
            && let Some(option) = error.message.text.split('\'').nth(1)
            && let Some(option) = option.strip_prefix("--")
            && let Some(option) = GrowingOption::ALL.into_iter().find(|it| it.name() == option)
        {
            *error = option.unknown_value(version);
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
                let value = value.trim().to_lowercase();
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

    fn diagnostic(&self) -> Diagnostic {
        let name = self.name;
        let text =
            format!("Option '{name}' has been removed. Please remove it from your configuration.");
        let instead = matches!(name, "importsNotUsedAsValues" | "preserveValueImports")
            .then(|| "Use 'verbatimModuleSyntax' instead.".into());
        let next = instead.into_iter().collect();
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

/// An option with values that not all versions know.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GrowingOption {
    Target,
    Module,
    Lib,
}

impl GrowingOption {
    const ALL: [Self; 3] = [Self::Target, Self::Module, Self::Lib];

    fn name(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Module => "module",
            Self::Lib => "lib",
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
            Self::Lib => &tsrs_tsoptions::LIBS,
        }
    }

    /// The first version since 5.5 that has a value.
    fn since(self, value: &str) -> TypeScriptVersion {
        match (self, value) {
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
            Self::Lib => false,
        }
    }

    /// The error for a value that a version does not know.
    fn unknown_value(self, version: TypeScriptVersion) -> Diagnostic {
        let values = self.values().iter().filter(|value| {
            self.since(value) <= version && !(version >= (6, 0) && self.is_deprecated(value))
        });
        let values: Vec<_> = values.map(|value| format!("'{value}'")).collect();
        let text =
            format!("Argument for '--{}' option must be: {}.", self.name(), values.join(", "));
        Diagnostic::global(6046, Category::Error, text)
    }
}

#[cfg(test)]
mod tests {
    use super::GrowingOption;

    /// How many libraries each version of TypeScript names in its error.
    #[test]
    fn libraries_of_each_version() {
        let count = |version| {
            let text = GrowingOption::Lib.unknown_value(version).message.text;
            text.matches("', '").count() + 1
        };
        // They also have `es2022.sharedmemory`, which later ones do not.
        assert_eq!([(5, 5), (5, 6)].map(count), [85 - 1, 86 - 1]);
        assert_eq!([(5, 7), (5, 8), (5, 9), (6, 0)].map(count), [94, 95, 97, 107]);
        assert_eq!(count((7, 0)), tsrs_tsoptions::LIBS.len());
    }
}
