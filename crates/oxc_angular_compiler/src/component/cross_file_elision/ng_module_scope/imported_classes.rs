//! What the entries of a component's `imports` and `deferredImports` are, wherever they are
//! declared, as ngtsc's metadata readers tell it.

use super::*;
use crate::component::cross_file_elision::is_declaration_file;

/// A class that an entry of `imports` or `deferredImports` names.
#[derive(Debug, Clone)]
pub(crate) struct ImportedClass {
    /// The file that declares it. Together with `name`, tells it apart from other classes.
    pub file: String,
    /// Its name there, or `default` for a class without one.
    pub name: String,
    pub kind: ImportedKind,
}

#[derive(Debug, Clone)]
pub(crate) enum ImportedKind {
    Directive {
        is_component: bool,
        /// `None` when it has none, or none that can be read.
        selector: Option<String>,
        /// `None` when it can't be read.
        standalone: Option<bool>,
    },
    Pipe {
        name: Option<String>,
        standalone: Option<bool>,
    },
    /// With the directives and pipes it exports, by file and name. Those are empty when one of
    /// them can't be read.
    NgModule {
        exports: Vec<(String, String)>,
    },
    /// A class without an Angular decorator.
    Undecorated,
}

impl CrossFileAnalyzer {
    /// The classes that `entry` names in `file`, whose text is `source`: one, or those of a list.
    /// One that can't be read is left out.
    pub(crate) fn imported_classes(
        &self,
        file: &Path,
        source: &str,
        entry: &Value<'_>,
        implicit_standalone: bool,
    ) -> Vec<ImportedClass> {
        let file = self.inner.set_compiled_source(file, source);
        let mut refs = Vec::new();
        let mut classes = Vec::new();
        if value_refs(entry, &file, &mut refs, false, false).is_some() {
            self.inner.collect_imported(&refs, None, implicit_standalone, &mut classes, 0);
        }
        classes
    }

    /// The key [`ImportedClass::file`] has for `file`.
    pub(crate) fn file_key(&self, file: &Path) -> String {
        self.inner.modules.real_path(&file.to_string_lossy())
    }
}

impl Inner {
    fn collect_imported(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        implicit_standalone: bool,
        classes: &mut Vec<ImportedClass>,
        depth: u16,
    ) {
        if depth > MAX_EXPORT_CHAIN {
            return;
        }
        for raw in refs {
            // A `ModuleWithProviders` is no entry of either field.
            let Some(class) = self.resolve_ref(raw, owner, 0).filter(|_| raw.method.is_none())
            else {
                continue;
            };
            let declared = self.declared(&class.decl);
            if let Some(Declared::List(items) | Declared::TypeList(items)) = declared.as_deref() {
                let owner = class.owner.as_deref();
                self.collect_imported(items, owner, implicit_standalone, classes, depth + 1);
                continue;
            }
            let Some(standalone) = self.standalone_of(&class.decl, implicit_standalone) else {
                continue;
            };
            let kind = match declared.as_deref() {
                Some(Declared::Directive { is_component, selector, .. }) => {
                    ImportedKind::Directive {
                        is_component: *is_component,
                        selector: selector.clone(),
                        standalone: standalone.value,
                    }
                }
                Some(Declared::Pipe { name }) => {
                    ImportedKind::Pipe { name: name.clone(), standalone: standalone.value }
                }
                Some(Declared::NgModule { exports, .. }) => {
                    let exports = self.exported_scope(&class, exports);
                    let exports = exports.iter().flat_map(|exports| exports.iter());
                    ImportedKind::NgModule {
                        exports: exports
                            .map(|item| {
                                (item.class.decl.file.clone(), item.class.decl.name.clone())
                            })
                            .collect(),
                    }
                }
                None if !standalone.is_decorated => ImportedKind::Undecorated,
                _ => continue,
            };
            let Decl { file, name } = class.decl;
            classes.push(ImportedClass { file, name, kind });
        }
    }

    /// The `standalone` of the class `decl`. `None` when it is no class that can be read.
    fn standalone_of(&self, decl: &Decl, implicit_standalone: bool) -> Option<Standalone> {
        let is_declaration = is_declaration_file(Path::new(&decl.file));
        self.parsed_file(&decl.file)?.with(|_, program, consts| {
            let class = find_class(program, &decl.name)?;
            if is_declaration {
                return Some(declared_standalone(class));
            }
            let mut decorated = ["Component", "Directive", "Pipe", "NgModule"]
                .iter()
                .filter_map(|kind| find_angular_class_decorator(&class.decorators, kind, consts));
            let Some(decorator) = decorated.next() else {
                return Some(Standalone { value: None, is_decorated: false });
            };
            let value = match crate::directive::class_decorator_config(decorator) {
                Some(config) => match crate::directive::config_property(config, "standalone") {
                    Some(expr) => match Evaluator::new(consts).evaluate(expr) {
                        Value::Bool(standalone) => Some(standalone),
                        _ => None,
                    },
                    None => Some(implicit_standalone),
                },
                None => Some(implicit_standalone),
            };
            Some(Standalone { value, is_decorated: true })
        })
    }
}

struct Standalone {
    value: Option<bool>,
    /// Whether the class has an Angular decorator, or a compiled one's static field.
    is_decorated: bool,
}

/// The `IsStandalone` of the type a declaration file gives `ɵcmp`, `ɵdir` or `ɵpipe`: `false`
/// without one, as for ngtsc's `DtsMetadataReader`.
fn declared_standalone(class: &Class<'_>) -> Standalone {
    let mut is_decorated = false;
    for element in &class.body.body {
        let ClassElement::PropertyDefinition(property) = element else { continue };
        let PropertyKey::StaticIdentifier(key) = &property.key else { continue };
        let index = match key.name.as_str() {
            "ɵcmp" | "ɵdir" => 7,
            "ɵpipe" => 2,
            "ɵmod" => {
                is_decorated = true;
                continue;
            }
            _ => continue,
        };
        let argument = property.type_annotation.as_ref().and_then(|ty| match &ty.type_annotation {
            TSType::TSTypeReference(reference) => {
                reference.type_arguments.as_ref()?.params.get(index)
            }
            _ => None,
        });
        let value = matches!(argument, Some(TSType::TSLiteralType(literal))
            if matches!(&literal.literal, TSLiteral::BooleanLiteral(value) if value.value));
        return Standalone { value: Some(value), is_decorated: true };
    }
    Standalone { value: None, is_decorated }
}
