//! The constructor a class inherits from a base declared in another file, for
//! NG2006, NG2016 (`strictInjectionParameters`) and NG2028. ngtsc's
//! `findInheritedCtor` reads the base through the whole program; the same-file
//! walk (`directive::inherited_ctor`) hands an imported base here, and the walk
//! goes on in the file that declares it.
//!
//! ```text
//! main.ts  C extends Base ──import──▶ resolve module ─▶ follow re-exports
//!                                       │                (barrels, export *,
//!                                       ▼                 default, ns.X)
//!                          base.ts  class Base / const Alias = Base
//!                                       │  the analyzer's parse of the file
//!                                       ▼
//!                          first_ctor ── imported base ──▶ (again)
//!                                       │  strict, and a parameter of a
//!                                       │  decorated class
//!                                       ▼
//!                          the file as when it is compiled itself: scoping,
//!                          ctor param type ends (imported types)
//! ```
//!
//! A base oxc can't follow (an unresolvable module, a package without
//! declarations, a namespace member, a dynamic `extends`) gives no error. The
//! files read are dependencies of the result.
//!
//! A base in a declaration file is NG2006 when it has no `ɵfac`. It is never
//! NG2016: the file doesn't say what `@Inject()` the parameters have.

use std::cell::{Cell, RefCell};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use rustc_hash::{FxHashMap, FxHashSet};

use super::ng_module_scope::{find_class, in_node_modules};
use super::{CrossFileAnalyzer, is_declaration_file};
use crate::component::tsconfig_lib::IteratorValue;
use crate::directive::{
    CtorKind, CtorScope, ImportedBase, InheritedCtor, StrictScope, collect_string_consts,
    first_ctor, first_ctor_of_alias, merged_namespace_scopes,
};

/// Memoized constructors of imported bases.
#[derive(Default)]
pub(super) struct CtorState {
    /// `(file, top-level name)` -> the first constructor from that base up. One
    /// not found within the step bound is kept too, which can only hide an
    /// error.
    ctors: RefCell<FxHashMap<(String, String), Option<InheritedCtor>>>,
    /// The bases being read, which can lead back to themselves.
    visiting: RefCell<FxHashSet<(String, String)>>,
}

impl CrossFileAnalyzer {
    /// The first constructor of `base`, imported in `from_file`, or of its
    /// bases. `None` when there is none, or when oxc can't follow the base.
    ///
    /// With `strict`, the iterator value of the compiled file's project: the
    /// constructor of a decorated class is checked for a parameter with no DI
    /// token ([`CtorKind::Invalid`]).
    pub(crate) fn imported_ctor(
        &self,
        from_file: &Path,
        base: &ImportedBase,
        strict: Option<IteratorValue>,
    ) -> Option<InheritedCtor> {
        let inner = &self.inner;
        // A package without declarations has no types, so no classes for
        // ngtsc. One shipped as source is not followed either.
        let skipped = |file: &str| in_node_modules(file) && !is_declaration_file(Path::new(file));
        let module = inner.resolve_types(&from_file.to_string_lossy(), &base.module)?;
        if skipped(&module) {
            return None;
        }
        let (file, name) = inner.find_export_path(&module, &base.path)?;
        if skipped(&file) {
            return None;
        }
        if !in_node_modules(&file) {
            inner.value_dependencies.borrow_mut().insert(file.clone());
        }
        let key = (file, name);
        if let Some(ctor) = inner.ctor.ctors.borrow().get(&key) {
            return ctor.clone();
        }
        if !inner.ctor.visiting.borrow_mut().insert(key.clone()) {
            return Some(InheritedCtor { class_name: key.1, kind: CtorKind::Circular });
        }
        let ctor = self.exported_ctor(&key.0, &key.1, base.steps_left, strict);
        inner.ctor.visiting.borrow_mut().remove(&key);
        inner.ctor.ctors.borrow_mut().insert(key, ctor.clone());
        ctor
    }

    /// [`Self::imported_ctor`] from the top-level binding `name` of `file`: a
    /// class declaration, or a `const` alias of one.
    fn exported_ctor(
        &self,
        file: &str,
        name: &str,
        steps: u32,
        strict: Option<IteratorValue>,
    ) -> Option<InheritedCtor> {
        let is_imported = Cell::new(false);
        let imported = |next: ImportedBase| {
            is_imported.set(true);
            self.imported_ctor(Path::new(file), &next, strict)
        };
        let ctor = self.inner.parsed_file(file)?.with(|allocator, program, consts| {
            let scope = CtorScope { consts, full: None };
            exported_ctor(allocator, program, name, scope, &imported, steps)
        })?;
        match strict {
            Some(iterator)
                if ctor.kind == CtorKind::Decorated
                    && !is_imported.get()
                    && !is_declaration_file(Path::new(file)) =>
            {
                self.checked_ctor(file, name, steps, iterator)
            }
            _ => Some(ctor),
        }
    }

    /// [`Self::exported_ctor`] for a constructor of `file` itself, with its
    /// parameters checked.
    fn checked_ctor(
        &self,
        file: &str,
        name: &str,
        steps: u32,
        iterator: IteratorValue,
    ) -> Option<InheritedCtor> {
        // The text the analyzer reads for the file (the compiled source when
        // it is the file being compiled), parsed here again: the scoping
        // sets ids on the AST, which the shared parse must not get.
        let source =
            self.inner.parsed_file(file)?.with(|_, program, _| program.source_text.to_string());
        let allocator = Allocator::default();
        let source_type = SourceType::from_path(file).unwrap_or_default();
        let parsed = Parser::new(&allocator, &source, source_type).parse();
        if parsed.fatal_error {
            return None;
        }
        let program: &Program<'_> = allocator.alloc(parsed.program);
        let semantic = SemanticBuilder::new().build(program).semantic;
        let mut import_map = crate::component::build_import_map(&allocator, &program.body, None);
        // The constructor parameter types that end at an interface, type
        // alias or `const enum` in another file, as when the file is
        // compiled (and with `iterator` from the compiled file's project).
        let classes = crate::util::declared_classes(program);
        let ends = crate::component::transform::imported_type_ends(
            &classes,
            &mut import_map,
            self,
            file,
            None,
        );
        let consts =
            ends.record(collect_string_consts(&allocator, program)).with_iterator_value(iterator);
        let classes: Vec<_> = classes.into_iter().map(|site| site.class).collect();
        let merged_namespaces = merged_namespace_scopes(program, semantic.scoping());
        let scope = StrictScope {
            scoping: semantic.scoping(),
            classes: &classes,
            merged_namespaces: &merged_namespaces,
        };
        let scope = CtorScope { consts: &consts, full: Some((&import_map, scope)) };
        exported_ctor(&allocator, program, name, scope, &|_| None, steps)
    }
}

/// The first constructor from the top-level binding `name` of `program` up.
fn exported_ctor<'a>(
    allocator: &'a Allocator,
    program: &'a Program<'a>,
    name: &str,
    scope: CtorScope<'_, 'a>,
    imported: &dyn Fn(ImportedBase) -> Option<InheritedCtor>,
    steps: u32,
) -> Option<InheritedCtor> {
    match find_class(program, name) {
        // ngtsc's `readBaseClass` takes only a named class
        // (`isNamedClassDeclaration`): an anonymous `export default class`
        // stops the walk, whatever its constructor or base.
        Some(class) if class.id.is_none() => None,
        Some(class) => first_ctor(class, scope, imported, steps),
        None => first_ctor_of_alias(allocator.alloc_str(name), scope, imported, steps),
    }
}
