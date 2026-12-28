//! How a check file refers to a class or type.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/imports/src/emitter.ts`, and what
//! asks it: `typecheck/src/type_constructor.ts` (`requiresInlineTypeCtor`) and
//! `typecheck/src/tcb_util.ts` (`checkIfGenericTypeBoundsCanBeEmitted`).

use std::borrow::Cow;

use super::Registry;
use crate::ids::{ClassId, FileId};
use crate::project::SymbolKind;
use crate::record::{ClassRecord, Root, SymbolRef};
use crate::reference::{Owner, Reference};

/// The path of a check file that ngtsc gives the path of its source: that of a `.mts`, `.cts` or
/// JavaScript file (`TypeCheckShimGenerator.shimPath`). `None` for a source with another path for
/// it.
///
/// In ngtsc's program for the check files it takes the place of the source. So its classes have no
/// type there, neither for its own blocks nor for those of other files, and nothing that depends on
/// such a type is an error. Here there is one program, so it gets a path of its own, and every
/// check file imports it from there.
pub fn check_file_in_place_of(source: &str) -> Option<String> {
    let has_other_path = source.ends_with(".ts") || source.ends_with(".tsx");
    (!has_other_path).then(|| format!("{source}.ngtypecheck.ts"))
}

/// The file that the code is written into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmitInto {
    /// The check file of a source file: a file of its own next to it.
    CheckFile(FileId),
    /// The source file itself, for an inline block or type constructor.
    SourceFile(FileId),
}

/// What a reference may be (`ImportFlags`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportFlags {
    /// Do not use an identifier of the file (`ForceNewImport`).
    pub force_new_import: bool,
    /// Name an export by its own name (`NoAliasing`).
    pub no_aliasing: bool,
    /// The reference is a type (`AllowTypeImports`).
    pub allow_type_imports: bool,
    /// Import a declaration file of the project by its path (`AllowRelativeDtsImports`).
    pub allow_relative_dts_imports: bool,
}

impl ImportFlags {
    /// For a class that a block uses as a value (`extractReferenceMetadata`).
    pub const VALUE: Self = Self {
        force_new_import: false,
        no_aliasing: true,
        allow_type_imports: false,
        allow_relative_dts_imports: false,
    };
    /// For a type in a type parameter or transform.
    pub const TYPE: Self =
        Self { allow_type_imports: true, allow_relative_dts_imports: true, ..Self::VALUE };
}

/// A reference in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Emitted<'p> {
    /// A name of the file: an identifier, or a member of a namespace (`ns.X`).
    Local(&'p str),
    /// An export of a module. The writer of the file imports the module: `i1.name`.
    Imported {
        /// The specifier.
        module: Cow<'p, str>,
        /// The name of the export.
        name: &'p str,
    },
}

/// Something to refer to: a class, or something else at the top level of a file.
struct Target<'p> {
    file: FileId,
    name: &'p str,
    owner: Owner<'p>,
    /// Whether it is no member of a namespace, which only an `import A = B.C` exports.
    is_top_level: bool,
    /// The class, if it is one.
    class: Option<ClassId>,
}

impl EmitInto {
    /// The source file, or the one that the check file is for.
    pub fn file(self) -> FileId {
        match self {
            Self::CheckFile(file) | Self::SourceFile(file) => file,
        }
    }
}

impl<'p> Registry<'p> {
    /// Refers to a class. Upstream tries `LocalIdentifierStrategy`, `AbsoluteModuleStrategy`, and
    /// `RelativePathStrategy` or, with `rootDirs`, `LogicalProjectStrategy`.
    ///
    /// # Errors
    /// Why there is no way, in upstream's words: `The symbol is not exported from ...`.
    pub fn emit_class(
        &self,
        reference: &Reference<'p>,
        into: EmitInto,
        flags: ImportFlags,
    ) -> Result<Emitted<'p>, String> {
        let class = self.class(reference.class);
        if let EmitInto::SourceFile(context) = into
            && let Some(name) = self.local_name(reference, context, flags)
        {
            return Ok(Emitted::Local(name));
        }
        let target = Target {
            file: reference.class.file,
            name: &class.name,
            owner: reference.owner,
            is_top_level: class.is_top_level,
            class: Some(reference.class),
        };
        self.emit(&target, into, flags)
    }

    /// The name that a file has for a class (`LocalIdentifierStrategy`). A check file has none.
    fn local_name(
        &self,
        reference: &Reference<'p>,
        context: FileId,
        flags: ImportFlags,
    ) -> Option<&'p str> {
        if reference.class.file == context {
            return Some(&self.class(reference.class).name);
        }
        if flags.force_new_import {
            return None;
        }
        let mut names = reference.identifiers.iter().chain(&reference.members);
        names.find(|(file, _)| *file == context).map(|(_, name)| *name)
    }

    /// Refers to a name in a type that `file` has. Use it to write a
    /// [`TypeText`](crate::record::TypeText) into another file.
    ///
    /// A type parameter is the name itself, as [`Emitted::Local`].
    ///
    /// # Errors
    /// Like [`Self::emit_class`]. Upstream then does not write the type at all.
    pub fn emit_type(
        &self,
        file: FileId,
        name: &'p SymbolRef,
        into: EmitInto,
    ) -> Result<Emitted<'p>, String> {
        self.emit_type_from(file, name, Owner::None, into, ImportFlags::TYPE)
    }

    /// Like [`Self::emit_type`], for a type that belongs to something with an owner, as that of the
    /// parameter of an imported function does (`viaModule` of `TypeTranslatorVisitor`). It is the
    /// owner of the names that the file of the type does not import from another module.
    ///
    /// # Errors
    /// Like [`Self::emit_type`].
    pub fn emit_type_from(
        &self,
        file: FileId,
        name: &'p SymbolRef,
        owner: Owner<'p>,
        into: EmitInto,
        flags: ImportFlags,
    ) -> Result<Emitted<'p>, String> {
        if let Root::TypeParameter(name) = &name.root {
            return Ok(Emitted::Local(name));
        }
        let unknown = || "Unable to resolve a type reference.".to_owned();
        let symbol = self.project().resolve(file, name).ok_or_else(unknown)?;
        let (name, is_top_level, class) = match symbol.kind {
            SymbolKind::Class(id) => {
                let class = self.class(id);
                (class.name.as_str(), class.is_top_level, Some(id))
            }
            SymbolKind::Declaration(declaration) => (declaration.name.as_str(), true, None),
            SymbolKind::Member(..) | SymbolKind::Module | SymbolKind::Global(_) => {
                return Err(unknown());
            }
        };
        if let EmitInto::SourceFile(context) = into
            && context == symbol.file
        {
            return Ok(Emitted::Local(name));
        }
        let owner = if symbol.owner == Owner::None { owner } else { symbol.owner };
        self.emit(&Target { file: symbol.file, name, owner, is_top_level, class }, into, flags)
    }

    fn emit(
        &self,
        target: &Target<'p>,
        into: EmitInto,
        flags: ImportFlags,
    ) -> Result<Emitted<'p>, String> {
        if let Owner::Module { specifier, from } = target.owner {
            return self.emit_absolute(target, specifier, from);
        }
        let project = self.project();
        let context = into.file();
        let (origin, path) = (project.path(context), project.path(target.file));
        let in_place = matches!(into, EmitInto::CheckFile(_)).then(|| self.in_place_of(target));
        let in_place = in_place.flatten();
        let root_dirs = &project.options().root_dirs;
        let logical_path = |path| logical_path(root_dirs, path, project.host().is_case_sensitive());
        let mut module = None;
        if !root_dirs.is_empty() {
            match logical_path(path) {
                None if !flags.allow_relative_dts_imports || !is_declaration_file(path) => {
                    return Err(format!("The file {path} is outside of the configured 'rootDir'."));
                }
                None => {}
                Some(target_path) => {
                    // Upstream has an assertion that a source file is in one of them.
                    let origin = logical_path(origin).unwrap_or(origin);
                    if origin == target_path && matches!(into, EmitInto::SourceFile(_)) {
                        return Err(format!("Unable to write a reference to {}.", target.name));
                    }
                    let in_place = in_place.as_deref().and_then(logical_path);
                    module = Some(relative_import(origin, in_place.unwrap_or(target_path)));
                }
            }
        }
        let name = self.exported_name(target, target.file);
        let name = name.ok_or_else(|| format!("The symbol is not exported from {path}."))?;
        let path = in_place.as_deref().unwrap_or(path);
        let mut module = module.unwrap_or_else(|| relative_import(origin, path));
        if project.options().needs_extensions && strip_extension(path) != path {
            module.push_str(if path.ends_with(".tsx") { ".jsx" } else { ".js" });
        }
        Ok(Emitted::Imported { module: Cow::Owned(module), name })
    }

    /// The specifier for a file from another one, by the path of its output. All ways of resolving
    /// modules know it, also those that want an extension, and it leads to the file whatever a
    /// package says about what it exports.
    pub fn specifier_of_output(&self, from: FileId, to: FileId) -> String {
        output_import(self.project().path(from), self.project().path(to))
    }

    /// The check file that other check files get instead of the file of the target. Only a file with
    /// a component has one.
    fn in_place_of(&self, target: &Target<'p>) -> Option<String> {
        let path = check_file_in_place_of(self.project().path(target.file))?;
        let mut classes = self.project().classes(target.file);
        classes.any(|class| has_component(self.class(class))).then_some(path)
    }

    /// Refers to something by an absolute specifier that a file has (`AbsoluteModuleStrategy`).
    fn emit_absolute(
        &self,
        target: &Target<'p>,
        specifier: &'p str,
        from: FileId,
    ) -> Result<Emitted<'p>, String> {
        let module = self
            .owning_module(specifier, from)
            .ok_or_else(|| format!("The module '{specifier}' could not be found."))?;
        let name = self.exported_name(target, module).ok_or_else(|| {
            let path = self.project().path(module);
            format!("The symbol is not exported from {path} (module '{specifier}').")
        })?;
        Ok(Emitted::Imported { module: Cow::Borrowed(specifier), name })
    }

    /// The file that a specifier of an [`Owner::Module`] leads to.
    pub(super) fn owning_module(&self, specifier: &str, from: FileId) -> Option<FileId> {
        let project = self.project();
        let known = project.record(from).and_then(|record| {
            record.modules.iter().position(|module| module.as_str() == specifier)
        });
        let known = known.and_then(|place| project.module(from, u32::try_from(place).ok()?));
        if known.is_some_and(|file| !project.is_block(file)) {
            return known;
        }
        // It is the specifier of a class that was completed with values of another file, or an ambient
        // module, which upstream doesn't find: it only looks for a file.
        let path = project.host().resolve_module(specifier, project.path(from));
        path.map(|path| project.file(&path))
    }

    /// The name by which a file exports something (`findExportedNameOfNode`). A `declare module` is no
    /// file.
    fn exported_name(&self, target: &Target<'p>, file: FileId) -> Option<&'p str> {
        if self.project().is_block(file) {
            return None;
        }
        if target.is_top_level {
            self.project().exports(file).name_of(target.file, target.name)
        } else {
            self.project().alias_of(file, target.class?)
        }
    }

    /// Whether the bounds of the type parameters of a class can be written into a file
    /// (`TypeParameterEmitter.canEmit`). Without type parameters, they can.
    pub fn can_emit_type_parameters(&self, class: ClassId, into: EmitInto) -> bool {
        self.class(class).type_parameters.iter().all(|parameter| {
            let mut bounds = parameter.constraint.iter().chain(&parameter.default);
            bounds.all(|bound| {
                !bound.is_ineligible
                    && bound.names().all(|(_, name)| self.emit_type(class.file, name, into).is_ok())
            })
        })
    }
}

fn has_component(class: &ClassRecord) -> bool {
    class.directive.as_ref().is_some_and(|directive| directive.component.is_some())
}

/// Whether a path is that of a declaration file.
fn is_declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|extension| path.ends_with(extension))
}

/// The path of a file from the longest of the `rootDirs` that it is in, without its extension
/// (`LogicalFileSystem.logicalPathOfFile`).
fn logical_path<'a>(
    root_dirs: &[String],
    path: &'a str,
    is_case_sensitive: bool,
) -> Option<&'a str> {
    let inside = root_dirs.iter().filter_map(|root| {
        let root = root.trim_end_matches('/');
        let logical = path.strip_prefix(root);
        let logical = logical.or_else(|| {
            if is_case_sensitive { None } else { strip_prefix_in_any_case(path, root) }
        })?;
        logical.starts_with('/').then_some(logical)
    });
    // There are no special `node_modules` directories in it.
    inside
        .filter(|logical| !logical.contains("/node_modules/"))
        .min_by_key(|logical| logical.len())
        .map(strip_extension)
}

/// What follows on `prefix` in a path of a file system that ignores the case of names, which compares
/// letter by letter.
fn strip_prefix_in_any_case<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let mut rest = path.chars();
    let is_prefix = prefix.chars().all(|expected| {
        let next = rest.next();
        next.is_some_and(|next| next == expected || next.to_lowercase().eq(expected.to_lowercase()))
    });
    is_prefix.then(|| rest.as_str())
}

/// `stripExtension`. Like upstream it does not know `.mts` and `.cts`.
fn strip_extension(path: &str) -> &str {
    let extensions = [".d.ts", ".ts", ".tsx", ".js"];
    extensions.iter().find_map(|extension| path.strip_suffix(extension)).unwrap_or(path)
}

/// See [`Registry::specifier_of_output`].
fn output_import(from: &str, to: &str) -> String {
    let extensions = [
        (".d.ts", ".js"),
        (".d.mts", ".mjs"),
        (".d.cts", ".cjs"),
        (".ts", ".js"),
        (".tsx", ".jsx"),
        (".mts", ".mjs"),
        (".cts", ".cjs"),
    ];
    let known = extensions
        .iter()
        .find_map(|(extension, output)| Some((to.strip_suffix(extension)?, *output)));
    let (stem, output) = known.unwrap_or((to, ""));
    let mut specifier = relative_path(from, stem);
    specifier.push_str(output);
    specifier
}

/// The specifier for a file from another one (`toRelativeImport`).
fn relative_import(from: &str, to: &str) -> String {
    relative_path(from, strip_extension(to))
}

/// The way from one file to another, or all of the other path if they have no root in common.
///
/// On Windows the `relative` of upstream ignores the case. Here only the root does not have to be
/// written alike: `c:/` or `C:/`, `//server/`. Below that the way leads to a file by the name that the
/// program has for it, as TypeScript reports an import that writes a name in another case.
fn relative_path(from: &str, to: &str) -> String {
    let root = |path: &str| if path.starts_with("//") { 3 } else { 1 };
    let root = root(from).max(root(to));
    let directory = from.rsplit_once('/').map_or("", |(directory, _)| directory);
    let directory: Vec<_> = directory.split('/').collect();
    let parts: Vec<_> = to.split('/').collect();
    let is_same = |&place: &usize| {
        let (from, to) = (directory[place], parts[place]);
        from == to || place < root && from.eq_ignore_ascii_case(to)
    };
    let shorter = directory.len().min(parts.len() - 1);
    let same = (0..shorter).take_while(is_same).count();
    if same < root {
        return to.to_owned();
    }
    let mut specifier = match directory.len() - same {
        0 => "./".to_owned(),
        up => "../".repeat(up),
    };
    specifier.push_str(&parts[same..].join("/"));
    specifier
}

#[cfg(test)]
mod tests {
    use super::{logical_path, output_import, relative_import};

    #[test]
    fn writes_the_specifier_of_a_file() {
        for (from, to, expected) in [
            ("/src/a.ts", "/src/b.ts", "./b"),
            ("/src/a.ts", "/src/b/c.d.ts", "./b/c"),
            ("/src/x/y/a.ts", "/src/b.component.ts", "../../b.component"),
            ("/src/x/a.ts", "/lib/b.d.ts", "../../lib/b"),
            ("/a.ts", "/b.tsx", "./b"),
            ("C:/src/x/a.ts", "C:/b.ts", "../../b"),
            // Windows writes the drive in one way for a link, and a shell in another.
            ("c:/app/src/a.ts", "C:/app/store/b.d.ts", "../store/b"),
            ("c:/a.ts", "C:/b.ts", "./b"),
            ("C:/app/a.ts", "D:/lib/b.d.ts", "D:/lib/b"),
            // The file is `b` in `app`, whatever the case of the directory of the other one.
            ("C:/App/src/a.ts", "C:/app/lib/b.ts", "../../app/lib/b"),
            ("//Server/share/src/a.ts", "//server/share/b.ts", "../b"),
            ("//server/a/a.ts", "//server/b/b.ts", "../b/b"),
            ("//server/a/a.ts", "//other/a/b.ts", "//other/a/b"),
            ("/server/a.ts", "//server/b.ts", "//server/b"),
        ] {
            assert_eq!(relative_import(from, to), expected);
        }
    }

    #[test]
    fn writes_the_specifier_of_an_output() {
        for (from, to, expected) in [
            ("/src/a.ts", "/src/b.ts", "./b.js"),
            ("/src/a.ts", "/src/b/c.d.mts", "./b/c.mjs"),
            ("/src/a.ts", "/src/c.d.ts", "./c.js"),
            ("/src/x/a.ts", "/src/b.tsx", "../b.jsx"),
            ("C:/src/a.ts", "C:/b.component.ts", "../b.component.js"),
            ("C:/src/a.ts", "c:/b.component.ts", "../b.component.js"),
            ("C:/src/a.ts", "D:/lib/b.d.cts", "D:/lib/b.cjs"),
        ] {
            assert_eq!(output_import(from, to), expected);
        }
    }

    #[test]
    fn finds_the_longest_root_directory() {
        let roots = ["/src".to_owned(), "/src/generated/".to_owned(), "/dist".to_owned()];
        for (path, expected) in [
            ("/src/app/a.ts", Some("/app/a")),
            ("/src/generated/app/a.ts", Some("/app/a")),
            ("/source/a.ts", None),
            ("/dist/node_modules/x/a.d.ts", None),
            ("/Src/app/a.ts", None),
        ] {
            assert_eq!(logical_path(&roots, path, true), expected, "{path}");
        }
    }

    #[test]
    fn finds_a_root_directory_in_another_case() {
        // The Kelvin sign is a `k` in another case, and needs more bytes.
        let roots = ["c:/Work/src".to_owned(), "C:/work/src/Übung/".to_owned()];
        for (path, expected) in [
            ("C:/work/Src/App/A.ts", Some("/App/A")),
            ("C:/wor\u{212a}/src/App/a.ts", Some("/App/a")),
            ("C:/work/src/übung/a.ts", Some("/a")),
            ("C:/work/source/a.ts", None),
            ("C:/work/src", None),
            ("C:/work", None),
        ] {
            assert_eq!(logical_path(&roots, path, false), expected, "{path}");
        }
    }
}
