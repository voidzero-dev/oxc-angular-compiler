//! The files and imports of a program, for `oxc_angular_project`.
//!
//! The project then reads a file as TypeScript does, and an import leads it to the same file.

use std::borrow::Cow;
use std::sync::{Arc, PoisonError, RwLock};

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_project::host::{
    AmbientModule, DeclaringFile, GlobalDeclaration, GlobalName, GlobalValue, Host,
};
use tsrs_ast::{
    Kind, Node, NodeList, SourceFile, Symbol, SymbolFlags, get_name_of_declaration,
    is_ambient_module, is_external_or_common_js_module, is_global_scope_augmentation,
};
use tsrs_compiler::Program;
use tsrs_core::compileroptions::{RESOLUTION_MODE_COMMON_JS, RESOLUTION_MODE_ESM};
use tsrs_core::{P, tspath};
use tsrs_scanner::skip_trivia;

use crate::additions::Additions;
use crate::overlay::Overlay;
use crate::session::with_large_stack;
use crate::source_text::SourceText;

/// The program of a [`Session`](crate::Session), which has another one after each change.
#[derive(Default)]
pub(crate) struct CurrentProgram(RwLock<Option<&'static Program>>);

impl CurrentProgram {
    /// Has to be called before the old program is freed. Waits for those who read that one.
    pub fn set(&self, program: Option<&'static Program>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = program;
    }
}

/// The files and imports of the program that a [`Session`](crate::Session) has at the time.
///
/// It knows the imports of files that are in the program, which is why the session has to see
/// a change before the project does.
#[derive(Clone)]
pub struct ProgramHost {
    pub(crate) overlay: Arc<Overlay>,
    pub(crate) program: Arc<CurrentProgram>,
    pub(crate) current_directory: String,
    pub(crate) additions: Arc<Additions>,
}

impl ProgramHost {
    fn read_file(&self, path: &str) -> Option<String> {
        // The text that the type checker sees, though there may be a newer one by now. The libraries
        // of TypeScript are on no disk.
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        match guard.and_then(|program| program.get_source_file(path)) {
            Some(file) => Some(self.additions.own_text(file).to_owned()),
            None => self.overlay.read(path),
        }
    }
}

impl Host for ProgramHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        self.read_file(path).map(Cow::Owned)
    }

    fn exists(&self, path: &str) -> bool {
        self.overlay.is_readable(path)
    }

    fn is_case_sensitive(&self) -> bool {
        self.overlay.is_case_sensitive()
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let program = (*guard)?;
        let case_sensitive = self.overlay.is_case_sensitive();
        let path = tspath::to_path(from, &self.current_directory, case_sensitive);
        let file = program.get_source_file_by_path(&path)?;
        // An import can have another mode than its file, if it is a `require` or says so.
        let own = program.get_default_resolution_mode_for_file(file);
        [own, RESOLUTION_MODE_ESM, RESOLUTION_MODE_COMMON_JS]
            .into_iter()
            .find_map(|mode| program.get_resolved_module(file, specifier, mode))
            .filter(|resolved| resolved.is_resolved())
            // JavaScript without types can be found, but be no file of the program. That can have the
            // file by another name than the import or the link of a package leads to.
            .and_then(|resolved| program.get_source_file(resolved.resolved_file_name))
            .map(|file| file.file_name().to_string())
    }

    fn global(&self, name: &str) -> Option<GlobalValue> {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let program = (*guard)?;
        with_large_stack(|| {
            program.bind_source_files();
            let files = program.get_source_files();
            let mut scripts =
                files.iter().filter(|file| file.external_module_indicator().is_none());
            scripts.find_map(|file| {
                let declaration = file.locals()?.lookup(name)?.value_declaration()?;
                let id = get_name_of_declaration(declaration)?;
                let path = file.file_name().to_owned();
                let source = SourceText::new(path.as_str(), file.text());
                let range = |node: P<Node>| {
                    let start = skip_trivia(&source.text, node.pos().source_offset()?);
                    let end = source.utf16(node.end().source_offset()?);
                    Some(SourceRange { start: source.utf16(start), end })
                };
                Some(GlobalValue {
                    declaration: range(declaration)?,
                    name: range(id)?,
                    path,
                    is_namespace: declaration.kind() == Kind::ModuleDeclaration,
                })
            })
        })
    }

    fn global_name(&self, name: &str) -> GlobalName {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let Some(program) = *guard else { return GlobalName::default() };
        with_large_stack(|| {
            program.bind_source_files();
            global_name(program, name)
        })
    }

    fn ambient_modules(&self) -> Vec<AmbientModule> {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let files = guard.map(Program::get_source_files).into_iter().flatten();
        let mut modules = Vec::new();
        for &file in files.filter(|file| has_ambient_modules(**file)) {
            let is_module = file.external_module_indicator().is_some();
            for (block, depth, node) in ambient_blocks(file) {
                if let Some(name) = node.name().filter(|_| !is_global_scope_augmentation(node)) {
                    modules.push(AmbientModule {
                        name: name.text().to_owned(),
                        path: file.file_name().to_owned(),
                        block,
                        is_augmentation: is_module || depth > 0,
                    });
                }
            }
        }
        modules
    }
}

/// The declaration of a value with its file, or of a type if there is no value.
struct Declared {
    file: P<SourceFile>,
    node: P<Node>,
    has_value: bool,
}

impl Declared {
    /// The declaration of a symbol, after `known` was found for others of the same name
    /// (`setValueDeclaration`).
    fn merge(known: Option<Self>, file: P<SourceFile>, symbol: P<Symbol>) -> Option<Self> {
        let value = symbol.value_declaration();
        let has_value = value.is_some() || symbol.flags().intersects(SymbolFlags::Alias);
        let first = || symbol.declarations().first().copied();
        let Some(node) = value.or_else(first) else { return known };
        // Others cannot be merged at all.
        let is_stronger = matches!(
            node.kind(),
            Kind::ClassDeclaration | Kind::FunctionDeclaration | Kind::EnumDeclaration
        );
        let stays = |known: &Self| match known.has_value {
            true => known.node.kind() != Kind::ModuleDeclaration || !is_stronger,
            false => !has_value,
        };
        known.filter(stays).or(Some(Self { file, node, has_value }))
    }
}

/// What declares a global name (`initializeChecker`). The files are bound.
fn global_name(program: &Program, name: &str) -> GlobalName {
    let files = program.get_source_files();
    let is_library = |file: P<SourceFile>| program.is_source_file_default_library(file.path());
    let mut found = None;
    let mut namespaces = Vec::new();
    let mut add_namespaces = |file: P<SourceFile>, symbol: P<Symbol>| {
        if symbol.flags().intersects(SymbolFlags::Namespace) && !is_library(file) {
            let nodes = symbol.declarations().iter().copied();
            let nodes = nodes.filter(|node| node.kind() == Kind::ModuleDeclaration);
            namespaces.extend(nodes.map(|node| declaring_file(file, node)));
        }
    };
    for &file in files.iter().filter(|file| !is_external_or_common_js_module(**file)) {
        if let Some(symbol) = file.locals().and_then(|locals| locals.lookup(name)) {
            found = Declared::merge(found, file, symbol);
            add_namespaces(file, symbol);
        }
    }
    let has_name = |file: &&P<SourceFile>| {
        file.global_exports().is_some_and(|exports| exports.lookup(name).is_some())
    };
    if found.is_none()
        && let Some(file) = files.iter().find(has_name)
    {
        let declaration = GlobalDeclaration::Module { path: file.file_name().to_owned() };
        return GlobalName { declaration, namespaces };
    }
    for &file in files {
        let nodes = file.module_augmentations().iter().filter_map(|name| name.parent());
        for node in nodes.filter(|node| is_global_scope_augmentation(*node)) {
            // The blocks of a file are one symbol.
            let symbol = node.symbol().filter(|it| it.declarations().first() == Some(&node));
            let exports = symbol.and_then(|symbol| symbol.exports());
            if let Some(symbol) = exports.and_then(|exports| exports.lookup(name)) {
                found = Declared::merge(found, file, symbol);
                add_namespaces(file, symbol);
            }
        }
    }
    namespaces.dedup();
    let declaration = match found {
        Some(Declared { file, .. }) if is_library(file) => GlobalDeclaration::Library,
        Some(Declared { file, node, .. }) => GlobalDeclaration::File(declaring_file(file, node)),
        None => GlobalDeclaration::Nowhere,
    };
    GlobalName { declaration, namespaces }
}

/// Where a global declaration is.
fn declaring_file(file: P<SourceFile>, node: P<Node>) -> DeclaringFile {
    let mut around = std::iter::successors(node.parent(), |node| node.parent());
    let block = around.find(|node| is_global_scope_augmentation(*node)).and_then(|block| {
        let mut blocks = ambient_blocks(file).into_iter();
        blocks.find(|(.., node)| *node == block).map(|(place, ..)| place)
    });
    DeclaringFile { path: file.file_name().to_owned(), block }
}

/// Whether a file can have a `declare module 'name'`. The parser notes them, but not those of a script
/// that is no declaration file.
fn has_ambient_modules(file: P<SourceFile>) -> bool {
    !file.ambient_module_names().is_empty()
        || !file.module_augmentations().is_empty()
        || !file.is_declaration_file()
            && file.external_module_indicator().is_none()
            && file.statements().nodes().iter().any(|node| node.kind() == Kind::ModuleDeclaration)
}

/// The `declare module 'name'` and `declare global` of a file in the order of the text, each with its
/// place and how many others are around it.
fn ambient_blocks(file: P<SourceFile>) -> Vec<(u32, u32, P<Node>)> {
    fn add(statements: P<NodeList>, depth: u32, blocks: &mut Vec<(u32, u32, P<Node>)>) {
        for &node in statements.nodes().iter().filter(|node| is_ambient_module(**node)) {
            let place = u32::try_from(blocks.len()).expect("fewer than 2^32 statements in a file");
            blocks.push((place, depth, node));
            if let Some(body) = node.body() {
                add(body.as_module_block().statements(), depth + 1, blocks);
            }
        }
    }
    let mut blocks = Vec::new();
    add(file.statements(), 0, &mut blocks);
    blocks
}
