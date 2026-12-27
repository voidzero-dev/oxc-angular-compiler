//! What this crate knows of a project, in the JSON form of `tools/oracle/describe.cjs`.
//!
//! The functions have the names of those of the `Describer` there, whose head describes the form.

use std::collections::VecDeque;
use std::collections::hash_map::Entry;

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};
use oxc_angular_binder::t2_api::{DirectiveId, MatchSource};
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::inheritance::FlatInput;
use oxc_angular_project::project::{ExportedSymbol, Project, Symbol, SymbolKind};
use oxc_angular_project::record::{
    ClassRecord, DeclarationKind, DirectiveRecord, Expression, GuardKind, InputRecord,
    InputTransform, Name, Place, Root, TransformFunction, TransformParameter, TypeText,
};
use oxc_angular_project::reference::{Owner, Reference};
use oxc_angular_project::registry::{
    ClassList, ComponentScope, Deferral, EmitInto, Emitted, HostDirective, ImportFlags, Registry,
    ResolvedBase, ScopeData, TemplateErrors,
};
use oxc_angular_project::scope::{ScopeDirective, TypeCheckScope, TypeCheckScopes};
use oxc_angular_project::sources::resources::is_template_missing;
use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};

/// Describes the classes of a project.
pub struct Describer<'r> {
    registry: &'r Registry<'r>,
    scopes: TypeCheckScopes<'r>,
    /// The classes of the source files with metadata, and those that they lead to, in the order of
    /// the oracle.
    classes: Vec<ClassId>,
    /// The module that each of them is known by, by the first reference that leads to it.
    owners: FxHashMap<ClassId, Owner<'r>>,
    /// The directory that the names of files are relative to, with a `/` at its end.
    root: &'r str,
}

/// An object without the entries that are `null` or `false`, which is most of the metadata.
pub fn compact(value: Value) -> Value {
    match value {
        Value::Object(entries) => entries
            .into_iter()
            .filter(|(_, value)| !matches!(value, Value::Null | Value::Bool(false)))
            .collect::<Map<_, _>>()
            .into(),
        other => other,
    }
}

fn span(place: SourceRange) -> Value {
    json!([place.start, place.end])
}

fn place(place: Option<Place>) -> Value {
    place.map_or(Value::Null, |place| span(place.0))
}

fn expression(expression: Option<&Expression>) -> Value {
    place(expression.map(|expression| expression.place))
}

fn names(names: &[Name]) -> Value {
    names.iter().map(Name::as_str).collect()
}

fn schemas(schemas: &[SchemaMetadata]) -> Value {
    schemas.iter().map(|schema| schema.name()).collect()
}

fn outputs(outputs: &ClassPropertyMapping<Binding<'_>>) -> Value {
    outputs
        .iter()
        .map(|output| json!([output.class_property_name, output.binding_property_name]))
        .collect()
}

/// A host directive: the class, and the bindings that are left.
fn matched(
    directive: &str,
    inputs: &ClassPropertyMapping<FlatInput<'_>>,
    bound_outputs: &ClassPropertyMapping<Binding<'_>>,
) -> Value {
    let inputs = inputs.iter().map(|input| {
        json!([input.record.class_property_name.as_str(), input.binding_property_name])
    });
    json!({
        "class": directive,
        "inputs": inputs.collect::<Vec<_>>(),
        "outputs": outputs(bound_outputs),
    })
}

/// A key with how the class was reached.
fn owned(key: &str, owner: Owner<'_>, is_synthetic: bool) -> String {
    let synthetic = if is_synthetic { " synthetic" } else { "" };
    match owner {
        Owner::None => format!("{key}{synthetic}"),
        Owner::Parent => format!("{key} of an unknown owner{synthetic}"),
        Owner::Module { specifier, .. } => format!("{key} via {specifier}{synthetic}"),
        Owner::Ambient => format!("{key} ambient{synthetic}"),
    }
}

impl<'r> Describer<'r> {
    /// Describes the classes of a registry.
    pub fn new(registry: &'r Registry<'r>, root: &'r str) -> Self {
        let mut classes = Vec::new();
        let mut owners = FxHashMap::default();
        let mut queue = known_classes(registry);
        while let Some((class, owner)) = queue.pop_front() {
            if let Entry::Vacant(entry) = owners.entry(class) {
                entry.insert(owner);
                classes.push(class);
                add_listed(registry, class, owner, &mut queue);
            }
        }
        Self { registry, scopes: TypeCheckScopes::new(registry), classes, owners, root }
    }

    /// The classes of the source files with metadata, and those that they lead to.
    pub fn reachable(&self) -> &[ClassId] {
        &self.classes
    }

    /// A reference in what a class lists.
    fn listed(&self, class: ClassId, reference: &Reference<'r>) -> String {
        let owner = self.owners.get(&class).copied().unwrap_or(Owner::None);
        self.reference(&reference.known_through(owner))
    }

    fn project(&self) -> &'r Project {
        self.registry.project()
    }

    /// The name of a file.
    pub fn relative(&self, file: FileId) -> &'r str {
        let path = self.project().path(file);
        match path.rfind("/node_modules/") {
            Some(at) => &path[at + 1..],
            None => path.strip_prefix(self.root).unwrap_or(path),
        }
    }

    /// The key of a class.
    pub fn key(&self, class: ClassId) -> String {
        let name = &self.registry.class(class).name;
        let classes = &self.project().record(class.file).expect("it has the class").classes;
        let key = format!("{}#{name}", self.relative(class.file));
        if classes.iter().filter(|other| other.name == *name).count() > 1 {
            return format!("{key}@{}", self.registry.class(class).place.0.class.start);
        }
        key
    }

    /// The class of a key.
    pub fn class(&self, key: &str) -> Option<ClassId> {
        let (file, name) = key.split_once('#').expect("a key has a name");
        let name = name.split_once('@').map_or(name, |(name, _)| name);
        // The directory of the packages can be a link: then its files have another path.
        let known = self.classes.iter().find(|class| self.relative(class.file) == file);
        let file = match known {
            Some(class) => class.file,
            None => self.project().file(&format!("{}{file}", self.root)),
        };
        let mut classes = self.project().classes(file);
        classes.find(|&class| self.registry.class(class).name == name && self.key(class) == key)
    }

    fn reference(&self, reference: &Reference<'_>) -> String {
        owned(&self.key(reference.class), reference.owner, reference.is_synthetic)
    }

    fn list(&self, class: ClassId, list: Option<&ClassList<'r>>) -> Value {
        list.map_or(Value::Null, |list| {
            list.references.iter().map(|reference| self.listed(class, reference)).collect()
        })
    }

    fn symbol(&self, symbol: &Symbol<'_>) -> Value {
        let file = self.relative(symbol.file);
        let key = match symbol.kind {
            SymbolKind::Class(class) | SymbolKind::Member(class, _) => self.key(class),
            SymbolKind::Declaration(declaration) => format!("{file}#{}", declaration.name),
            SymbolKind::Module => file.to_owned(),
            SymbolKind::Global(name) => format!("lib#{name}"),
        };
        owned(&key, symbol.owner, false).into()
    }

    /// The names in a type, with what they are.
    fn type_references(&self, file: FileId, text: &'r TypeText) -> Map<String, Value> {
        let describe = |(name, symbol): (&str, &'r _)| {
            let value = match symbol {
                oxc_angular_project::record::SymbolRef { root: Root::TypeParameter(_), .. } => {
                    "param".into()
                }
                symbol => self
                    .project()
                    .resolve(file, symbol)
                    .map_or(Value::Null, |symbol| self.symbol(&symbol)),
            };
            (name.to_owned(), value)
        };
        text.names().map(describe).collect()
    }

    /// Where a class is, and its type parameters.
    pub fn declaration(&self, class: ClassId) -> Value {
        let record = self.registry.class(class);
        let parameters = record.type_parameters.iter().map(|parameter| {
            let bounds = parameter.constraint.iter().chain(&parameter.default);
            json!({
                "name": parameter.name.as_str(),
                "text": parameter.print(|text| Some(text.text.to_string())),
                "references": bounds
                    .flat_map(|text| self.type_references(class.file, text))
                    .collect::<Map<_, _>>(),
            })
        });
        compact(json!({
            "pos": record.place.0.full_start,
            "span": span(record.place.0.class),
            "name": span(record.place.0.name),
            "typeParameters": (parameters.len() > 0).then(|| parameters.collect::<Vec<_>>()),
        }))
    }

    fn inputs<'i>(
        &self,
        inputs: impl Iterator<Item = (FileId, &'r InputRecord, &'i str)>,
    ) -> Value {
        inputs
            .map(|(file, input, binding_property_name)| {
                compact(json!({
                    "class": input.class_property_name.as_str(),
                    "binding": binding_property_name,
                    "required": input.required,
                    "signal": input.is_signal,
                    "transform": input
                        .transform
                        .as_deref()
                        .map(|transform| self.transform(file, transform)),
                }))
            })
            .collect()
    }

    /// The type of the `transform` of an input.
    fn transform(&self, file: FileId, transform: &'r InputTransform) -> Value {
        let unknown = json!({"type": "UnknownKeyword", "in": null, "via": null, "references": {}});
        let (file, owner, text) = match transform {
            InputTransform::Unknown => return unknown,
            InputTransform::Type(text) => (file, Owner::None, text),
            InputTransform::Function(TransformFunction { symbol, .. }) => {
                let Some(symbol) = self.project().resolve(file, symbol) else {
                    return Value::Null;
                };
                match symbol.kind {
                    SymbolKind::Declaration(declaration) => match &declaration.kind {
                        DeclarationKind::Function(function) => match &function.transform {
                            TransformParameter::Typed(text) => (symbol.file, symbol.owner, text),
                            TransformParameter::None => return unknown,
                            _ => return Value::Null,
                        },
                        _ => return Value::Null,
                    },
                    _ => return Value::Null,
                }
            }
        };
        json!({
            "type": &*text.text,
            "in": self.relative(file),
            "via": match owner {
                Owner::Module { specifier, .. } => Some(specifier),
                _ => None,
            },
            "references": self.type_references(file, text),
        })
    }

    fn host_directives(
        &self,
        class: ClassId,
        host_directives: Option<&[HostDirective<'r>]>,
    ) -> Value {
        let bindings = |bindings: Option<&Vec<(&str, &str)>>| {
            bindings.map(|bindings| {
                bindings
                    .iter()
                    .map(|&(name, alias)| (name.to_owned(), alias.into()))
                    .collect::<Map<_, _>>()
            })
        };
        host_directives.map_or(Value::Null, |host_directives| {
            host_directives
                .iter()
                .map(|host| {
                    json!({
                        "directive": self.listed(class, &host.directive),
                        "isForwardReference": host.is_forward_reference,
                        "inputs": bindings(host.inputs.as_ref()),
                        "outputs": bindings(host.outputs.as_ref()),
                    })
                })
                .collect()
        })
    }

    /// The part of the metadata that no base class changes.
    fn own_directive(&self, class: ClassId, own: &DirectiveRecord) -> Value {
        let record = self.registry.class(class);
        let lists = self.registry.directive_lists(class);
        let component = own.component.as_deref();
        let is_declaration_file =
            self.project().record(class.file).is_some_and(|file| file.is_declaration_file);
        let has_errors = |list: &Option<ClassList<'_>>| list.as_ref().is_some_and(|l| l.has_errors);
        json!({
            "name": record.name.as_str(),
            "isComponent": component.is_some(),
            "selector": own.selector.as_deref(),
            "exportAs": own.export_as.as_deref().map(names),
            "isStandalone": own.is_standalone,
            "isSignal": own.is_signal,
            "isPoisoned": own.is_poisoned
                || has_errors(&lists.imports)
                || has_errors(&lists.deferred_imports)
                || lists.has_host_directive_errors
                || is_template_missing(self.project(), class),
            "isGeneric": !record.type_parameters.is_empty(),
            "inputFieldNamesFromMetadataArray":
                (!is_declaration_file).then(|| names(&own.input_fields_from_metadata_array)),
            "queries": names(&own.queries),
            "ngTemplateGuards": own
                .ng_template_guards
                .iter()
                .map(|guard| {
                    let kind = match guard.kind {
                        GuardKind::Invocation => "invocation",
                        GuardKind::Binding => "binding",
                    };
                    json!([guard.input_name.as_str(), kind])
                })
                .collect::<Vec<_>>(),
            "hasNgTemplateContextGuard": own.has_ng_template_context_guard,
            "hasNgFieldDirective": own.has_ng_field_directive,
            "imports": self.list(class, lists.imports.as_ref()),
            "rawImports": expression(component.and_then(|component| component.imports.as_ref())),
            "foreignImports": component
                .and_then(|component| component.foreign_imports.as_deref())
                .map(names),
            "deferredImports": self.list(class, lists.deferred_imports.as_ref()),
            "deferredImportsByBlock": lists.deferred_imports_by_block.as_ref().map(|blocks| {
                let all = self.list(class, lists.deferred_imports.as_ref());
                blocks
                    .iter()
                    .map(|(block, places)| {
                        let refs = places.iter().map(|&place| &all[place as usize]);
                        json!([block, refs.collect::<Vec<_>>()])
                    })
                    .collect::<Vec<_>>()
            }),
            "schemas": component
                .and_then(|component| component.schemas.as_deref())
                .map(schemas),
            "animationTriggerNames": component
                .and_then(|component| component.animation_trigger_names.as_ref())
                .map(|triggers| {
                    json!({
                        "includesDynamicAnimations": triggers.includes_dynamic_animations,
                        "staticTriggerNames": names(&triggers.static_trigger_names),
                    })
                }),
            "ngContentSelectors": self.project().ng_content_selectors(class).map(names),
            "preserveWhitespaces":
                component.is_some_and(|component| component.preserve_whitespaces),
            "assumedToExportProviders":
                is_declaration_file && component.is_some() && own.is_standalone,
            "selectorlessEnabled": component.is_some_and(|component| component.is_selectorless),
            "localReferencedSymbols": component
                .and_then(|component| component.local_referenced_symbols.as_deref())
                .map(names),
            "decorator": place(own.decorator),
        })
    }

    /// A recording like that of the oracle, with the parts that this crate knows. `flattened` has all
    /// fields.
    pub fn all(&self) -> Value {
        let project = self.project();
        let is_directive = |&class: &ClassId| project.class(class).directive.is_some();
        let sources = project.sources();
        let directives =
            sources.iter().flat_map(|&file| project.classes(file)).filter(is_directive);
        let by_name = |describe: &dyn Fn(FileId) -> Value| -> Map<String, Value> {
            sources.iter().map(|&file| (self.relative(file).to_owned(), describe(file))).collect()
        };
        json!({
            "files": by_name(&|file| self.file(file)),
            "classes": self
                .reachable()
                .iter()
                .map(|&class| (self.key(class), self.entry(class)))
                .collect::<Map<_, _>>(),
            "scopes": directives
                .map(|class| (self.key(class), self.component_scope(class)))
                .collect::<Map<_, _>>(),
            "references": by_name(&|file| self.references(file).into()),
            "structuralDiagnostics":
                sources.iter().flat_map(|&file| self.diagnostics(file, &|_| false)).collect::<Vec<_>>(),
        })
    }

    /// All of a class.
    fn entry(&self, class: ClassId) -> Value {
        let mut entry = self.declaration(class);
        let parts = [
            ("directive", self.directive(class)),
            ("flattened", self.flattened(class)),
            ("resolvedHostDirectives", self.resolved_host_directives(class)),
            ("pipe", self.pipe(class)),
            ("ngModule", self.ng_module(class)),
            ("scope", self.ng_module_scope(class)),
        ];
        for (name, part) in parts {
            if let Some(part) = part {
                entry[name] = part;
            }
        }
        entry
    }

    /// The metadata of a directive without that of its base classes.
    pub fn directive(&self, class: ClassId) -> Option<Value> {
        let own = self.registry.own_directive(class)?;
        let members = &own.members;
        let lists = self.registry.directive_lists(class);
        let mut value = self.own_directive(class, own);
        let inputs = members
            .inputs
            .iter()
            .map(|input| (class.file, input, input.binding_property_name.as_str()));
        merge(
            &mut value,
            json!({
                "baseClass": match self.registry.base_class(class) {
                    ResolvedBase::None => Value::Null,
                    ResolvedBase::Class(reference) => self.reference(reference).into(),
                    ResolvedBase::Dynamic | ResolvedBase::Circular(_) => "dynamic".into(),
                },
                "isStructural": members.is_structural,
                "inputs": self.inputs(inputs),
                "outputs": members
                    .outputs
                    .iter()
                    .map(|output| {
                        json!([
                            output.class_property_name.as_str(),
                            output.binding_property_name.as_str(),
                        ])
                    })
                    .collect::<Vec<_>>(),
                "hostDirectives": self.host_directives(class, lists.host_directives.as_deref()),
                "coercedInputFields": names(&members.coerced_input_fields),
                "restrictedInputFields": names(&members.restricted_input_fields),
                "stringLiteralInputFields": names(&members.string_literal_input_fields),
                "undeclaredInputFields": names(&members.undeclared_input_fields),
                "publicMethods": names(&members.public_methods),
            }),
        );
        Some(compact(value))
    }

    /// The metadata of a directive with that of its base classes. The oracle only writes what they
    /// change; `compare::flattened` adds the rest to it.
    pub fn flattened(&self, class: ClassId) -> Option<Value> {
        let flat = self.registry.directive(class)?;
        let mut value = self.own_directive(class, flat.own);
        merge(
            &mut value,
            json!({
                "baseClass": flat.is_dynamic.then_some("dynamic"),
                "isStructural": flat.is_structural,
                "inputs": self.flat_inputs(&flat.inputs),
                "outputs": outputs(&flat.outputs),
                "hostDirectives": self.host_directives(class, flat.host_directives.as_deref()),
                "coercedInputFields": flat.coerced_input_fields,
                "restrictedInputFields": flat.restricted_input_fields,
                "stringLiteralInputFields": flat.string_literal_input_fields,
                "undeclaredInputFields": flat.undeclared_input_fields,
                "publicMethods": flat.public_methods,
            }),
        );
        Some(compact(value))
    }

    fn flat_inputs(&self, inputs: &ClassPropertyMapping<FlatInput<'r>>) -> Value {
        self.inputs(
            inputs.iter().map(|input| (input.file, input.record, input.binding_property_name)),
        )
    }

    /// The host directives as they apply, those of host directives too.
    pub fn resolved_host_directives(&self, class: ClassId) -> Option<Value> {
        self.registry.directive_lists(class).host_directives.as_ref().filter(|h| !h.is_empty())?;
        let resolved = self.registry.host_directives(class).iter();
        Some(
            resolved
                .map(|host| {
                    let directive = self.listed(class, &host.directive);
                    matched(&directive, &host.inputs, &host.outputs)
                })
                .collect(),
        )
    }

    /// The metadata of a pipe.
    pub fn pipe(&self, class: ClassId) -> Option<Value> {
        let pipe = self.registry.pipe(class)?;
        Some(compact(json!({
            "name": pipe.name.as_deref(),
            "nameExpr": place(pipe.name_place),
            "isStandalone": pipe.is_standalone,
            "isPure": pipe.is_pure.map_or_else(|| "unknown".into(), Value::Bool),
            "decorator": place(pipe.decorator),
        })))
    }

    /// The metadata of an NgModule.
    pub fn ng_module(&self, class: ClassId) -> Option<Value> {
        let ng_module = self.registry.ng_module(class)?;
        let lists = self.registry.ng_module_lists(class);
        let is_declaration_file =
            self.project().record(class.file).is_some_and(|file| file.is_declaration_file);
        let raw = |list: Option<&Expression>| expression(list.filter(|_| !is_declaration_file));
        Some(compact(json!({
            "declarations": self.list(class, Some(&lists.declarations)),
            "imports": self.list(class, Some(&lists.imports)),
            "exports": self.list(class, Some(&lists.exports)),
            "schemas": schemas(&ng_module.schemas),
            "isPoisoned": ng_module.is_poisoned || lists.exports.has_errors,
            "rawDeclarations": raw(ng_module.declarations.as_ref()),
            "rawImports": raw(ng_module.imports.as_ref()),
            "rawExports": raw(ng_module.exports.as_ref()),
            "decorator": place(ng_module.decorator),
            "mayDeclareProviders": is_declaration_file || ng_module.providers.is_some(),
        })))
    }

    fn scope_data(&self, class: ClassId, data: &ScopeData<'r>) -> Value {
        let dependencies = data.dependencies.iter().map(|dep| self.listed(class, &dep.reference));
        json!({"dependencies": dependencies.collect::<Vec<_>>(), "isPoisoned": data.is_poisoned})
    }

    /// The scope of an NgModule, `null` if it has none.
    pub fn ng_module_scope(&self, class: ClassId) -> Option<Value> {
        self.registry.ng_module(class)?;
        let Some(scope) = self.registry.ng_module_scope(class) else { return Some(Value::Null) };
        let exported = self.scope_data(class, &scope.exported);
        Some(match &scope.compilation {
            Some(compilation) => json!({
                "compilation": self.scope_data(class, compilation),
                "exported": exported,
                "schemas": schemas(scope.schemas),
            }),
            None => json!({"exported": exported}),
        })
    }

    /// The scope that the template of a component is checked in.
    pub fn component_scope(&self, class: ClassId) -> Value {
        let scope = self.registry.component_scope(class);
        let checked = self.scopes.of(class);
        let (kind, ng_module) = match scope {
            None => (None, None),
            Some(ComponentScope::NgModule(ng_module)) => {
                (Some("ngModule"), Some(self.key(*ng_module)))
            }
            Some(ComponentScope::Standalone(_)) => (Some("standalone"), None),
            Some(ComponentScope::Selectorless(_)) => (Some("selectorless"), None),
        };
        let mut value = json!({"kind": kind, "ngModule": ng_module});
        merge(&mut value, self.type_check_scope(class, &checked));
        value
    }

    fn type_check_scope(&self, class: ClassId, scope: &TypeCheckScope<'_>) -> Value {
        let directives = |ids: &[DirectiveId]| -> Value {
            ids.iter().map(|id| self.scope_directive(&scope.directives[id.index()])).collect()
        };
        let groups = scope.groups.iter().map(|(name, group)| {
            // The last one is the directive of the selector, the others its host directives.
            let last = group.last().expect("a group has its directive");
            let mut value = self.scope_directive(&scope.directives[last.index()]);
            if let Some(name) = name {
                value["name"] = (*name).into();
            }
            value
        });
        let foreign = scope.foreign_matcher.as_ref().and_then(|_| {
            let component = self.registry.own_directive(class)?.component.as_deref()?;
            component.foreign_imports.as_deref().map(names)
        });
        let pipes = scope.pipes.iter().map(|pipe| {
            let mut value = json!({"name": pipe.name, "class": self.reference(pipe.reference)});
            deferred(&mut value, pipe.deferral);
            value
        });
        let in_scope = scope.in_scope.iter().map(|directive| {
            let mut value = json!({"class": self.reference(&directive.reference)});
            deferred(&mut value, &directive.deferral);
            value
        });
        json!({
            "matcher": scope.matcher.as_ref().map(|_| groups.collect::<Vec<_>>()),
            "directives": in_scope.collect::<Vec<_>>(),
            "pipes": pipes.collect::<Vec<_>>(),
            "foreign": foreign,
            "schemas": schemas(scope.schemas),
            "isPoisoned": scope.is_poisoned,
            "directivesOnHost": scope.directives_on_host.as_deref().map(directives),
        })
    }

    fn scope_directive(&self, directive: &ScopeDirective<'_>) -> Value {
        if directive.match_source == MatchSource::HostDirective {
            let reference = self.reference(&directive.reference);
            return matched(&reference, directive.inputs, directive.outputs);
        }
        let mut value = json!({"class": self.reference(&directive.reference)});
        deferred(&mut value, directive.deferral);
        value
    }

    /// How the check file of a source file refers to what its components use.
    pub fn references(&self, file: FileId) -> Map<String, Value> {
        let into = EmitInto::CheckFile(file);
        let mut references = Map::new();
        let mut add = |reference: &Reference<'r>| {
            let mut value = match self.registry.emit_class(reference, into, ImportFlags::VALUE) {
                Ok(Emitted::Local(name)) => json!({"local": name}),
                Ok(Emitted::Imported { module, name }) => json!({"module": module, "name": name}),
                Err(reason) => json!({"error": reason.replace(self.root, "")}),
            };
            value["requiresInlineTypeCtor"] =
                (!self.registry.can_emit_type_parameters(reference.class, into)).into();
            references.insert(self.reference(reference), value);
        };
        for class in self.project().classes(file) {
            if self.registry.own_directive(class).is_none() {
                continue;
            }
            add(&Reference::to(class));
            let scope = self.scopes.of(class);
            let groups = scope.groups.iter().flat_map(|(_, group)| group);
            for id in groups.chain(scope.directives_on_host.iter().flatten()) {
                add(&scope.directives[id.index()].reference);
            }
            scope.pipes.iter().for_each(|pipe| add(pipe.reference));
        }
        references
    }

    /// What `export default a.b` names, if a file exports it. Anything else is what it is.
    fn named(&self, file: FileId, name: &Name) -> (FileId, Name) {
        let project = self.project();
        let declaration = |file, name| project.record(file).and_then(|it| it.declaration(name));
        if let Some(DeclarationKind::Entity(entity)) = declaration(file, name).map(|it| &it.kind)
            && let Some(symbol) = &entity.symbol
            && let Some(found) = project.resolve(file, symbol)
        {
            let name = match found.kind {
                SymbolKind::Class(class) => &project.class(class).name,
                SymbolKind::Declaration(declaration) => &declaration.name,
                _ => return (file, name.clone()),
            };
            let is_known = match (declaration(found.file, name), found.kind) {
                (Some(known), SymbolKind::Declaration(found)) => std::ptr::eq(known, found),
                (Some(known), _) => matches!(known.kind, DeclarationKind::Class(_)),
                _ => false,
            };
            if is_known {
                return (found.file, name.clone());
            }
        }
        (file, name.clone())
    }

    /// The modules and exports of a file.
    pub fn file(&self, file: FileId) -> Value {
        let record = self.project().record(file);
        let modules = record.map_or(&[][..], |record| &record.modules);
        let imports = (0..).zip(modules).map(|(module, specifier)| {
            let target = self.project().module(file, module);
            (specifier.to_string(), target.map(|target| self.relative(target)).into())
        });
        let exports = self.project().exports(file).by_name.iter().map(|(name, symbol)| {
            let value = match symbol {
                ExportedSymbol::Declaration { file, name } => {
                    let (file, name) = &self.named(*file, name);
                    let record = self.project().record(*file);
                    if let Some(index) = record.and_then(|record| record.class_named(name)) {
                        self.key(ClassId { file: *file, index })
                    } else {
                        // What has no name is called by its kind.
                        let declaration = record.and_then(|record| record.declaration(name));
                        let kind = declaration.map(|declaration| &declaration.kind);
                        let name = match (name.as_str(), kind) {
                            ("default", Some(DeclarationKind::Function(_))) => {
                                "FunctionDeclaration"
                            }
                            ("default", Some(DeclarationKind::Type)) => "ClassDeclaration",
                            ("default", Some(DeclarationKind::Property(_))) => "default",
                            ("default", _) => "ExportAssignment",
                            ("export=", _) => "BinaryExpression",
                            (name, _) => name,
                        };
                        format!("{}#{name}", self.relative(*file))
                    }
                }
                ExportedSymbol::Namespace(file) => self.relative(*file).to_owned(),
                ExportedSymbol::Global { name, .. } => format!("global {name}"),
            };
            (name.to_string(), value.into())
        });
        json!({
            "imports": imports.collect::<Map<_, _>>(),
            "exports": record
                .is_some_and(|record| record.is_module && record.json.is_none())
                .then(|| exports.collect::<Map<_, _>>()),
        })
    }

    /// The errors of a source file. `cannot_import` says for which components a class of the scope
    /// that their template uses cannot be imported.
    pub fn diagnostics(
        &self,
        file: FileId,
        cannot_import: &dyn Fn(&ClassRecord) -> bool,
    ) -> Vec<Value> {
        let name = |file| self.relative(file);
        let diagnostics = self.project().classes(file).flat_map(|class| {
            let error = cannot_import(self.project().class(class))
                .then(|| self.registry.import_error(class, &|_| true));
            let found = TemplateErrors { import: error.flatten(), ..TemplateErrors::default() };
            self.registry.class_diagnostics(class, found)
        });
        let diagnostics = diagnostics.map(|diagnostic| {
            let related = diagnostic.related.iter().map(|related| {
                json!({
                    "file": name(related.file),
                    "start": related.range.start,
                    "length": related.range.end - related.range.start,
                    "message": related.message.replace(self.root, ""),
                })
            });
            json!({
                "code": -990_000 - i64::from(diagnostic.code),
                "category": 1,
                "file": name(diagnostic.file),
                "start": diagnostic.range.start,
                "length": diagnostic.range.end - diagnostic.range.start,
                "message": diagnostic.message.replace(self.root, ""),
                "related": related.collect::<Vec<_>>(),
            })
        });
        diagnostics.collect()
    }
}

/// The classes of the source files with metadata: the directives, then the pipes and the NgModules.
fn known_classes<'r>(registry: &Registry<'r>) -> VecDeque<(ClassId, Owner<'r>)> {
    let project = registry.project();
    let kinds: [fn(&Registry<'r>, ClassId) -> bool; 3] = [
        |registry, class| registry.own_directive(class).is_some(),
        |registry, class| registry.pipe(class).is_some(),
        |registry, class| registry.ng_module(class).is_some(),
    ];
    let classes = kinds.into_iter().flat_map(|has_kind| {
        let classes = project.sources().iter().flat_map(|&file| project.classes(file));
        classes.filter(move |&class| has_kind(registry, class))
    });
    classes.map(|class| (class, Owner::None)).collect()
}

/// Adds the classes that the metadata of a class has, in the order of the oracle.
fn add_listed<'r>(
    registry: &'r Registry<'r>,
    class: ClassId,
    owner: Owner<'r>,
    queue: &mut VecDeque<(ClassId, Owner<'r>)>,
) {
    let mut add = |reference: &Reference<'r>| {
        queue.push_back((reference.class, reference.known_through(owner).owner));
    };
    // A class with an error in a list has no metadata.
    if registry.own_directive(class).is_some() {
        if let ResolvedBase::Class(base) = registry.base_class(class) {
            add(base);
        }
        let lists = registry.directive_lists(class);
        for list in lists.imports.iter().chain(&lists.deferred_imports) {
            list.references.iter().for_each(&mut add);
        }
        lists.host_directives.iter().flatten().for_each(|host| add(&host.directive));
        if let Some(ComponentScope::Selectorless(scope)) = registry.component_scope(class) {
            scope.dependencies.iter().for_each(|(_, dependency)| add(&dependency.reference));
        }
    }
    if registry.ng_module(class).is_none() {
        return;
    }
    let lists = registry.ng_module_lists(class);
    for list in [&lists.declarations, &lists.imports, &lists.exports] {
        list.references.iter().for_each(&mut add);
    }
    if let Some(scope) = registry.ng_module_scope(class) {
        let data = scope.compilation.as_ref().unwrap_or(&scope.exported);
        data.dependencies.iter().for_each(|dependency| add(&dependency.reference));
    }
}

fn deferred(value: &mut Value, deferral: &Deferral<'_>) {
    match deferral {
        Deferral::None => {}
        Deferral::AnyBlock => value["deferred"] = true.into(),
        Deferral::Blocks(blocks) => value["deferred"] = blocks.as_slice().into(),
    }
}

fn merge(value: &mut Value, other: Value) {
    if let (Value::Object(value), Value::Object(other)) = (value, other) {
        value.extend(other);
    }
}
