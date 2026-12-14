//! NG2016 (`strictInjectionParameters`) for a base class declared in another
//! file. ngtsc's `findInheritedCtor` reads the base through the whole
//! program; the same-file walk (`directive::invalid_ctor_from`) hands an
//! imported base here, and the walk goes on in the file that declares it,
//! with that file's imports, declarations and scoping, as when it is
//! compiled itself.
//!
//! ```text
//! main.ts  C extends Base ──import──▶ resolve module ─▶ follow re-exports
//!                                       │                (barrels, export *,
//!                                       ▼                 default, ns.X)
//!                          base.ts  class Base / const Alias = Base
//!                                       │  parse + scoping, ctor param
//!                                       ▼  type ends (imported types)
//!                          invalid_ctor_from ── imported base ──▶ (again)
//! ```
//!
//! A base oxc can't follow (an unresolvable module, a `.d.ts` or package
//! file, a namespace member, a dynamic `extends`) gives no error. The files
//! read are dependencies of the result.

use std::cell::RefCell;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use rustc_hash::{FxHashMap, FxHashSet};

use super::ng_module_scope::{find_class, in_node_modules};
use super::{CrossFileAnalyzer, is_declaration_file};
use crate::component::tsconfig_lib::IteratorValue;
use crate::directive::{
    ImportedBase, StrictScope, collect_string_consts, invalid_ctor_from, invalid_ctor_of_alias,
    merged_namespace_scopes,
};

/// Memoized NG2016 verdicts of imported bases.
#[derive(Default)]
pub(super) struct CtorState {
    /// `(file, top-level name)` -> the name of the base whose constructor is
    /// invalid, if any. A verdict cut short by the step bound is kept too,
    /// which can only hide an error.
    verdicts: RefCell<FxHashMap<(String, String), Option<String>>>,
    /// The bases being read: an `extends` cycle across files has no verdict.
    visiting: RefCell<FxHashSet<(String, String)>>,
}

impl CrossFileAnalyzer {
    /// For NG2016: the name of the class whose constructor `base`, imported
    /// in `from_file`, has (itself, or the first of its bases with a
    /// constructor), when that constructor has a parameter with no DI token
    /// and ngtsc registers the class as invalid. `None` when it has none, or
    /// when oxc can't follow the base.
    ///
    /// `iterator` is whether the project's lib gives `Iterator` a value, as
    /// for the file being compiled.
    pub(crate) fn imported_invalid_ctor(
        &self,
        from_file: &Path,
        base: &ImportedBase,
        iterator: IteratorValue,
    ) -> Option<String> {
        let inner = &self.inner;
        // ngtsc reports nothing for a compiled base (`isFromDtsFile`), and
        // NG2006 for one with no `ɵfac`, which oxc does not report. A package
        // shipped as source is not followed either. A package module is not
        // read at all (its typings can be large).
        let skipped = |file: &str| is_declaration_file(Path::new(file)) || in_node_modules(file);
        let module = inner.resolve_types(&from_file.to_string_lossy(), &base.module)?;
        if skipped(&module) {
            return None;
        }
        let (file, name) = inner.find_export_path(&module, &base.path)?;
        if skipped(&file) {
            return None;
        }
        inner.value_dependencies.borrow_mut().insert(file.clone());
        let key = (file, name);
        if let Some(verdict) = inner.ctor.verdicts.borrow().get(&key) {
            return verdict.clone();
        }
        if !inner.ctor.visiting.borrow_mut().insert(key.clone()) {
            return None;
        }
        let verdict = self.class_invalid_ctor(&key.0, &key.1, base.steps_left, iterator);
        inner.ctor.visiting.borrow_mut().remove(&key);
        inner.ctor.verdicts.borrow_mut().insert(key, verdict.clone());
        verdict
    }

    /// The NG2016 walk from the top-level binding `name` of `file`: a class
    /// declaration, or a `const` alias of one.
    fn class_invalid_ctor(
        &self,
        file: &str,
        name: &str,
        steps: u32,
        iterator: IteratorValue,
    ) -> Option<String> {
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
        let program: &oxc_ast::ast::Program<'_> = allocator.alloc(parsed.program);
        let semantic = SemanticBuilder::new().build(program).semantic;
        let mut import_map = crate::component::build_import_map(&allocator, &program.body, None);
        // The constructor parameter types that end at an interface, type
        // alias or `const enum` in another file, as when the file is
        // compiled (and with `iterator` from the compiled file's project).
        let (const_enums, no_values) =
            crate::component::transform::imported_type_ends(program, &mut import_map, self, file);
        let consts = collect_string_consts(&allocator, program)
            .with_imported_const_enums(const_enums)
            .with_imported_no_values(no_values)
            .with_iterator_value(iterator);
        let classes: Vec<_> =
            crate::util::declared_classes(program).into_iter().map(|site| site.class).collect();
        let merged_namespaces = merged_namespace_scopes(program, semantic.scoping());
        let scope = StrictScope {
            scoping: semantic.scoping(),
            classes: &classes,
            merged_namespaces: &merged_namespaces,
        };
        let from_file = Path::new(file);
        let imported = |next: ImportedBase| self.imported_invalid_ctor(from_file, &next, iterator);
        match find_class(program, name) {
            // ngtsc's `readBaseClass` takes only a named class
            // (`isNamedClassDeclaration`): an anonymous `export default
            // class` stops the walk, whatever its constructor or base.
            Some(class) if class.id.is_none() => None,
            Some(class) => invalid_ctor_from(class, &import_map, &consts, scope, &imported, steps),
            None => invalid_ctor_of_alias(
                allocator.alloc_str(name),
                &import_map,
                &consts,
                scope,
                &imported,
                steps,
            ),
        }
    }
}
