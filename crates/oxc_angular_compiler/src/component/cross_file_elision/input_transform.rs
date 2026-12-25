//! The type `static ngAcceptInputType_x: T;` of an input whose transform is a
//! function of another file, for the `.d.ts`. ngtsc prints the type of its
//! first parameter, with an import for every type of another file
//! (`TypeEmitter`).
//!
//! What can't be read gives `None`, and the declaration says `unknown`.

use std::path::Path;

use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, ImportDeclarationSpecifier, Program, Statement,
};
use rustc_hash::FxHashSet;

use super::ng_module_scope::{in_node_modules, is_relative};
use super::{CrossFileAnalyzer, Inner};
use crate::directive::imported_transform_type;
use crate::r3::CORE;

/// Where a type is declared: a file, and a name at its top level.
type TypeDecl = (String, String);

impl CrossFileAnalyzer {
    /// The type of the first parameter of the function `name` that `module`,
    /// imported by `from_file`, exports. `type_ref` writes the reference to an
    /// export of a module (specifier, export name) into the `.d.ts`.
    ///
    /// The function of a package is only read with `packages`: its typings can
    /// be large.
    pub(crate) fn imported_transform_type(
        &self,
        from_file: &Path,
        module: &str,
        name: &str,
        core_ns: &str,
        packages: bool,
        type_ref: &mut dyn FnMut(&str, &str) -> String,
    ) -> Option<String> {
        // `booleanAttribute` and `numberAttribute` take `unknown`
        if module == CORE {
            return None;
        }
        let inner = &self.inner;
        let entry = inner.resolve_types(&from_file.to_string_lossy(), module)?;
        if in_node_modules(&entry) && !packages {
            return None;
        }
        let (file, local) = inner.find_export_path(&entry, &[name.to_string()])?;
        // A type is imported from the package the function comes from, or
        // from the file that declares it.
        let owner = (!is_relative(module)).then_some((module, entry.as_str()));
        inner.parsed_file(&file)?.with(|_, program, consts| {
            imported_transform_type(consts, program, &local, core_ns, &mut |spec, name| {
                let spec = match spec {
                    Some(spec) if !is_relative(spec) => return Some(type_ref(spec, name)),
                    spec => spec,
                };
                let (decl_file, decl_name) = match spec {
                    Some(spec) => inner.find_type(&inner.resolve_types(&file, spec)?, name)?,
                    None => (file.clone(), name.to_string()),
                };
                let decl = (decl_file, decl_name);
                // The name `module` exports it as, by preference its own
                let exported_by = |module: &str| {
                    [decl.1.as_str(), "default"].into_iter().find(|name| {
                        inner.find_type(module, name).is_some_and(|found| found == decl)
                    })
                };
                if let Some((specifier, entry)) = owner {
                    return Some(type_ref(specifier, exported_by(entry)?));
                }
                let name = exported_by(&decl.0)?;
                let path = inner.make_relative_path(from_file.parent()?, Path::new(&decl.0))?;
                Some(type_ref(path.strip_suffix(".d").unwrap_or(&path), name))
            })
        })
    }
}

impl Inner {
    /// The declaration of the type or value `file` exports as `name`,
    /// following re-exports, type-only ones too.
    fn find_type(&self, file: &str, name: &str) -> Option<TypeDecl> {
        // Modules can `export *` from each other, and by many ways.
        let mut seen = FxHashSet::default();
        let mut next = vec![(file.to_string(), name.to_string())];
        while let Some((file, name)) = next.pop() {
            if !seen.insert((file.clone(), name.clone())) {
                continue;
            }
            let parsed = self.parsed_file(&file);
            match parsed.and_then(|file| file.with(|_, program, _| type_export(program, &name))) {
                Some(TypeExport::Declared(local)) => return Some((file, local)),
                Some(TypeExport::From(spec, name)) => {
                    next.extend(self.resolve_types(&file, &spec).map(|file| (file, name)));
                }
                Some(TypeExport::Stars(specs)) => {
                    let files = specs.iter().rev();
                    let files = files.filter_map(|spec| self.resolve_types(&file, spec));
                    next.extend(files.map(|file| (file, name.clone())));
                }
                None => {}
            }
        }
        None
    }
}

/// How a file exports a name.
enum TypeExport {
    /// The file declares it, as the name.
    Declared(String),
    /// It is the export `.1` of the module `.0`.
    From(String, String),
    /// One of the `export *` modules may have it.
    Stars(Vec<String>),
}

/// How `program` exports `name`.
fn type_export(program: &Program<'_>, name: &str) -> Option<TypeExport> {
    let mut stars = Vec::new();
    for stmt in &program.body {
        match stmt {
            Statement::ExportDeclaration(decl) if declares(&decl.declaration, name) => {
                return Some(TypeExport::Declared(name.to_string()));
            }
            Statement::ExportNamedDeclaration(decl) => {
                if let Some(spec) = decl.specifiers.iter().find(|s| s.exported.name() == name) {
                    return local_type(program, &spec.local.name());
                }
            }
            Statement::ExportFromDeclaration(decl) => {
                if let Some(spec) = decl.specifiers.iter().find(|s| s.exported.name() == name) {
                    let source = decl.source.value.as_str()?;
                    return Some(TypeExport::From(source.into(), spec.local.name().to_string()));
                }
            }
            Statement::ExportAllDeclaration(decl) if decl.exported.is_none() => {
                stars.extend(decl.source.value.as_str().map(ToString::to_string));
            }
            Statement::ExportDefaultDeclaration(decl) if name == "default" => {
                let id = match &decl.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        class.id.as_ref()?.name
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(decl) => decl.id.name,
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        return local_type(program, &id.name);
                    }
                    _ => return None,
                };
                return Some(TypeExport::Declared(id.to_string()));
            }
            _ => {}
        }
    }
    (name != "default").then_some(TypeExport::Stars(stars))
}

/// What the top-level name `local` of `program` is: a declaration, or an
/// import.
fn local_type(program: &Program<'_>, local: &str) -> Option<TypeExport> {
    program.body.iter().find_map(|stmt| {
        if let Statement::ImportDeclaration(import) = stmt {
            return import.specifiers.iter().flatten().find_map(|spec| {
                let imported = match spec {
                    ImportDeclarationSpecifier::ImportSpecifier(s) if s.local.name == local => {
                        s.imported.name().to_string()
                    }
                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s)
                        if s.local.name == local =>
                    {
                        "default".to_string()
                    }
                    _ => return None,
                };
                Some(TypeExport::From(import.source.value.as_str()?.into(), imported))
            });
        }
        let declared = match stmt {
            Statement::ExportDeclaration(decl) => declares(&decl.declaration, local),
            _ => stmt.as_declaration().is_some_and(|decl| declares(decl, local)),
        };
        declared.then(|| TypeExport::Declared(local.to_string()))
    })
}

/// Whether `declaration` declares the type `name`.
fn declares(declaration: &Declaration<'_>, name: &str) -> bool {
    match declaration {
        Declaration::ClassDeclaration(class) => class.id.as_ref().is_some_and(|id| id.name == name),
        Declaration::TSInterfaceDeclaration(decl) => decl.id.name == name,
        Declaration::TSTypeAliasDeclaration(decl) => decl.id.name == name,
        Declaration::TSEnumDeclaration(decl) => decl.id.name == name,
        _ => false,
    }
}
