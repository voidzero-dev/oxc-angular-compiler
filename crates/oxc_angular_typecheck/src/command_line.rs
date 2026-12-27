//! The command line of ngc.
//!
//! Ports `readCommandLineAndConfiguration` of `compiler-cli/src/main.ts`, up to where it reads the
//! tsconfig ([`Config::read`](crate::config::Config::read)).

use std::sync::Arc;

use tsrs_core::arena::Region;
use tsrs_core::{CompilerOptions, Tristate};
use tsrs_tsoptions::CompilerOptionsValue;
use tsrs_vfs::{FS, bundled};

use crate::config::{ConfigHost, without_place};
use crate::diagnostic::Diagnostic;
use crate::library::InstalledTypeScript;
use crate::overlay::{Overlay, OverlayFs};
use crate::own_parsing::name_known_values;

/// The options that ngc reads itself. What TypeScript says about them does not count.
const NGC_OPTIONS: [&str; 5] = ["i18nFile", "i18nFormat", "locale", "missingTranslation", "watch"];

/// What the arguments of `ngc` say.
#[derive(Clone, Debug)]
pub struct CommandLine {
    /// The absolute path of `--project`, which can be that of a directory. Default: the current
    /// directory.
    pub project: String,
    /// The options of TypeScript, which win over those of the tsconfig. There is always `noEmit`.
    pub options: CompilerOptions,
    /// What is wrong with the arguments. ngc stops here if there is anything.
    pub errors: Vec<Diagnostic>,
}

impl CommandLine {
    /// Reads arguments. Relative paths in them start at `current_directory`.
    pub fn parse(arguments: &[String], current_directory: &str, files: &Arc<Overlay>) -> Self {
        let fs: Arc<dyn FS> = Arc::new(bundled::wrap_fs(OverlayFs(Arc::clone(files))));
        let host = ConfigHost::new(Arc::clone(&fs), current_directory);
        let region = Region::new(64 << 10);
        // Nothing of the region is left in the result.
        let _scope = region.enter();
        let command_line = tsrs_tsoptions::parse_command_line(arguments, &host);
        let mut options =
            command_line.compiler_options().map_or_default(|options| (*options).clone());
        options.no_emit = Tristate::True;
        // Its path is made absolute when it is used: an error names it as it was given.
        if let CompilerOptionsValue::Object(given) = &command_line.raw
            && let Some(CompilerOptionsValue::String(root_dir)) = given.get("rootDir")
        {
            options.root_dir.clone_from(root_dir);
        }
        let project = match options.project.as_str() {
            "" => ".",
            project => project,
        };
        let mut errors = errors_for_empty_values(arguments, &host).unwrap_or_else(|| {
            command_line.errors.iter().map(|error| without_place(error)).collect()
        });
        // Of a chain, upstream only looks at a message without explanations.
        errors.retain(|error| {
            !error.message.next.is_empty()
                || !NGC_OPTIONS.iter().any(|name| error.message.text.contains(name))
        });
        let project = host.absolute_path(project);
        if errors.iter().any(|error| error.code == 6046) {
            let typescript = InstalledTypeScript::find(&project, &*fs);
            name_known_values(typescript.map_or((6, 0), |it| it.version), &mut errors);
        }
        for error in errors.iter_mut().filter(|error| error.code == 5083) {
            // As the argument names it.
            let names = arguments.iter().filter_map(|argument| argument.strip_prefix('@'));
            let is_missing = |name: &&str| {
                let path = host.absolute_path(name);
                error.message.text.split('\'').nth(1).is_some_and(|missing| missing == path)
            };
            if let Some(name) = names.into_iter().find(is_missing) {
                error.message.text = format!("Cannot read file '{name}'.");
            }
        }
        Self { project, errors, options }
    }

    /// The path of the tsconfig that [`Config::read`](crate::config::Config::read) reads for
    /// `project`. There may be no such file.
    pub fn tsconfig(&self, files: &Arc<Overlay>) -> String {
        let fs: Arc<dyn FS> = Arc::new(OverlayFs(Arc::clone(files)));
        ConfigHost::new(fs, "/").project_file(&self.project)
    }
}

/// All errors, if an option has an empty value that it cannot have. To TypeScript 5 and 6, that is
/// none. 7 takes it.
fn errors_for_empty_values(arguments: &[String], host: &ConfigHost) -> Option<Vec<Diagnostic>> {
    let has_empty = |pair: &[String]| pair[0].starts_with('-') && pair[1].is_empty();
    if !arguments.windows(2).any(has_empty) {
        return None;
    }
    let mut errors = Vec::new();
    let mut lacks_value = false;
    let mut rest = arguments;
    while !rest.is_empty() {
        let empty = rest.windows(2).position(has_empty);
        // It is an option without a value if it is the last argument.
        let (read, after) = rest.split_at(empty.map_or(rest.len(), |option| option + 1));
        let command_line = tsrs_tsoptions::parse_command_line(read, host);
        lacks_value |= empty.is_some() && command_line.errors.iter().any(|it| it.code() == 6044);
        errors.extend(command_line.errors.iter().map(|error| without_place(error)));
        rest = if empty.is_some() { &after[1..] } else { after };
    }
    lacks_value.then_some(errors)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::CommandLine;
    use crate::overlay::Overlay;

    fn files() -> Arc<Overlay> {
        let files = Overlay::in_memory();
        files.set("/work/app/tsconfig.json", "{}");
        files.set("/work/tsconfig.app.json", "{}");
        files.set("/work/args.txt", "--strict -p app");
        files.set("/work/old/tsconfig.json", "{}");
        let typescript = r#"{ "name": "typescript", "version": "5.6.3" }"#;
        files.set("/work/old/node_modules/typescript/package.json", typescript);
        files
    }

    fn parse(arguments: &[&str]) -> CommandLine {
        let arguments: Vec<String> = arguments.iter().map(ToString::to_string).collect();
        CommandLine::parse(&arguments, "/work", &files())
    }

    fn codes(arguments: &[&str]) -> Vec<i32> {
        parse(arguments).errors.iter().map(|error| error.code).collect()
    }

    #[test]
    fn finds_the_tsconfig() {
        for (arguments, project) in [
            (&[][..], "/work/tsconfig.json"),
            (&["-p", "app"], "/work/app/tsconfig.json"),
            (&["--project", "tsconfig.app.json"], "/work/tsconfig.app.json"),
            (&["--PROJECT", "./app/"], "/work/app/tsconfig.json"),
            (&["-p", "/work/missing.json"], "/work/missing.json"),
            (&["@args.txt"], "/work/app/tsconfig.json"),
            (&["app/main.ts"], "/work/tsconfig.json"),
        ] {
            assert_eq!(parse(arguments).tsconfig(&files()), project, "{arguments:?}");
        }
    }

    #[test]
    fn reads_options_of_typescript() {
        let options =
            parse(&["--strict", "false", "--target", "es2022", "--noEmit", "false"]).options;
        assert!(options.strict.is_false());
        assert_eq!(options.target, tsrs_core::ScriptTarget::ES2022);
        assert!(options.no_emit.is_true(), "a type check never emits");
    }

    #[test]
    fn names_values_of_the_installed_typescript() {
        let values = |project: &str| {
            let mut errors = parse(&["-p", project, "--target", "es1"]).errors;
            errors.remove(0).message.text
        };
        assert!(values("app").ends_with("'es2025', 'esnext'."), "{}", values("app"));
        assert!(values("old").ends_with("'es2023', 'esnext'."), "{}", values("old"));
    }

    #[test]
    fn reports_what_ngc_reports() {
        const NONE: [i32; 0] = [];
        assert_eq!(codes(&["--strictTemplates"]), [5023]);
        assert_eq!(codes(&["--project"]), [6044]);
        assert_eq!(codes(&["-p", ""]), [6044]);
        assert_eq!(
            codes(&["--nope", "--rootDir", "", "--target", "", "--also"]),
            [5023, 6044, 6044, 6046, 5023]
        );
        // To a flag, it is a file of its own.
        assert_eq!(codes(&["-p", "app", "--strict", "", "--locale", ""]), NONE);
        assert_eq!(codes(&["--target", "es1"]), [6046]);
        // As the argument names it.
        let missing = &parse(&["@missing.txt"]).errors[0].message.text;
        assert_eq!(missing, "Cannot read file 'missing.txt'.");
        // Those of ngc itself.
        assert_eq!(codes(&["-w", "--i18nFile", "a.xlf", "--missingTranslation=error"]), NONE);
        assert_eq!(codes(&["--watch=false", "--no-watch", "--locale"]), NONE);
    }
}
