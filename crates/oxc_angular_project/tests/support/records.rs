//! Makes the records of a project from a recording of the oracle.
//!
//! With these, what is computed from records can be tested before the files are read right. They
//! have what the recording has: no positions of single references, no templates, host bindings or
//! types of transforms, and every reference leads directly to its class.

use std::cell::RefCell;

use oxc_allocator::Allocator;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_project::ids::FileId;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::record::{
    AnimationTriggerNames, BaseClass, ClassPlace, ClassRecord, ComponentRecord, Constructor,
    Declaration, DeclarationKind, DeferredImports, DirectiveRecord, Export, ExportTarget,
    Expression, FileContent, FileRecord, Foreign, ForeignFile, GuardKind, HostBindings,
    ImportBinding, InheritedMembers, InputRecord, Local, Name, NgContentSelectors, NgModuleRecord,
    OutputRecord, OwningModule, PipeRecord, Place, Referenced, Root, SymbolRef, TemplateGuard,
    TypeHole, TypeParameter, TypeText, Value,
};
use oxc_angular_project::sources::read_json;
use oxc_span::Span;
use rustc_hash::FxHashMap;
use serde_json::Value as Json;

use super::golden::Golden;

/// A project whose records are made from a recording.
pub fn project(golden: &Golden, options: Options) -> Project {
    let mut project = Project::new(Box::new(golden.host()), options);
    let mut files: FxHashMap<&str, Vec<(&str, &Json)>> = FxHashMap::default();
    for (key, entry) in golden.part("classes") {
        let (file, name) = key.split_once('#').expect("a key has a name");
        files.entry(file).or_default().push((name, entry));
    }
    // A recording has them by name, and a file in the order of the text.
    for classes in files.values_mut() {
        classes.sort_by_key(|(_, entry)| entry["pos"].as_u64());
    }
    let mut owners = FxHashMap::default();
    golden.part("classes").values().for_each(|entry| add_owners(entry, &mut owners));
    let loader = Loader { golden, classes: files, owners };
    let listed = golden.part("files").keys().map(String::as_str);
    let mut names: Vec<&str> = listed.chain(loader.classes.keys().copied()).collect();
    names.sort_unstable();
    names.dedup();
    let records: Vec<_> =
        names.into_iter().map(|name| (golden.path(name), loader.file(&project, name))).collect();
    for (path, record) in records {
        project.insert(&path, FileContent::Module(Box::new(record)));
    }
    let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
    project.set_sources(&sources);
    project
}

/// Finds the specifiers by which classes are known: `<class> via <specifier>` in any list.
fn add_owners<'g>(value: &'g Json, owners: &mut FxHashMap<&'g str, &'g str>) {
    match value {
        Json::String(text) => {
            if let Some((class, specifier)) = text.split_once(" via ")
                && class.contains('#')
            {
                owners.entry(class).or_insert(specifier);
            }
        }
        Json::Array(values) => values.iter().for_each(|value| add_owners(value, owners)),
        Json::Object(entries) => entries.values().for_each(|value| add_owners(value, owners)),
        _ => {}
    }
}

struct Loader<'g> {
    golden: &'g Golden,
    /// The specifier by which a class is known.
    owners: FxHashMap<&'g str, &'g str>,
    /// The classes of a file by their name, with `@<start>` if it has two of it.
    classes: FxHashMap<&'g str, Vec<(&'g str, &'g Json)>>,
}

/// A file while it is made.
#[derive(Clone, Copy)]
struct File<'l, 'g> {
    loader: &'l Loader<'g>,
    project: &'l Project,
    name: &'g str,
    /// The specifier by which the class is known that is being made, in a declaration file. What
    /// it lists is known by the same, and the file does not say so.
    owner: Option<&'g str>,
    /// The specifiers that the file has.
    modules: &'l RefCell<Vec<Name>>,
}

fn strings(value: &Json) -> Box<[Name]> {
    value.as_array().into_iter().flatten().map(|name| name.as_str().unwrap().into()).collect()
}

fn text(value: &Json) -> Name {
    value.as_str().expect("a string").into()
}

fn flag(value: &Json) -> bool {
    value.as_bool().unwrap_or(false)
}

fn place(value: &Json) -> Option<Place> {
    let at = |index| u32::try_from(value[index].as_u64()?).ok();
    Some(Place::new(at(0)?, at(1)?))
}

fn schemas(value: &Json) -> Box<[SchemaMetadata]> {
    let schema = |name: &Name| match name.as_str() {
        "custom-elements" => SchemaMetadata::CustomElements,
        "no-errors-schema" => SchemaMetadata::NoErrors,
        other => panic!("unknown schema {other}"),
    };
    strings(value).iter().map(schema).collect()
}

/// The name of a class without the `@<start>` that a second class of the name has.
fn class_name(name: &str) -> &str {
    name.split_once('@').map_or(name, |(name, _)| name)
}

impl<'g> Loader<'g> {
    fn file(&self, project: &Project, name: &'g str) -> FileRecord {
        // The recording says nothing of what a JSON file has.
        if name.ends_with(".json") {
            let text = project.host().read(&self.golden.path(name)).expect("the file is there");
            return read_json(&text, &Allocator::default());
        }
        let modules = RefCell::default();
        let file = File { loader: self, project, name, owner: None, modules: &modules };
        let classes = self.classes.get(name).map_or(&[][..], Vec::as_slice);
        let entry = self.golden.part("files").get(name);
        let mut record = FileRecord {
            is_declaration_file: name.ends_with(".d.ts"),
            is_module: entry.is_none_or(|entry| !entry["exports"].is_null()),
            classes: classes
                .iter()
                .map(|&(name, entry)| {
                    let key = format!("{}#{name}", file.name);
                    let owner = self.owners.get(key.as_str()).copied();
                    let owner = owner.filter(|_| file.name.ends_with(".d.ts"));
                    File { owner, ..file }.class(name, entry)
                })
                .collect(),
            ..FileRecord::default()
        };

        let mut modules: Vec<Name> = modules.into_inner();
        let mut exports: Vec<Export> = Vec::new();
        let mut declarations: Vec<Declaration> = Vec::new();
        for (index, (name, _)) in (0..).zip(classes).filter(|(_, (name, _))| !name.contains('@')) {
            let kind = DeclarationKind::Class(index);
            declarations.push(Declaration { name: (*name).into(), kind });
        }
        let module_of = |path: String, modules: &mut Vec<Name>| {
            let place = modules.iter().position(|known| *known == path.as_str());
            let place = place.unwrap_or_else(|| {
                modules.push(path.as_str().into());
                modules.len() - 1
            });
            u32::try_from(place).unwrap()
        };
        for (exported, target) in entry.and_then(|e| e["exports"].as_object()).into_iter().flatten()
        {
            let Some(target) = target.as_str() else {
                // It leads nowhere: to a name that the file does not declare.
                let name = Name::from(exported.as_str());
                let target = ExportTarget::Local(name.clone());
                exports.push(Export { name, target, is_declaration: true });
                continue;
            };
            let target = match target.split_once('#') {
                Some((file, declared)) if file == name => {
                    let index = classes.iter().position(|(name, _)| *name == declared);
                    let declared: Name = class_name(declared).into();
                    if declarations.iter().all(|known| known.name != declared) {
                        let kind = match index {
                            Some(index) => DeclarationKind::Class(u32::try_from(index).unwrap()),
                            // `exports.default = value`
                            None if declared == "default" => {
                                DeclarationKind::Property(Place::new(0, 0))
                            }
                            None => DeclarationKind::Type,
                        };
                        declarations.push(Declaration { name: declared.clone(), kind });
                    }
                    ExportTarget::Local(declared)
                }
                Some((file, declared)) => ExportTarget::From {
                    module: module_of(self.golden.path(file), &mut modules),
                    name: self.exported_name(file, target).unwrap_or(class_name(declared)).into(),
                },
                None => ExportTarget::Namespace {
                    module: module_of(self.golden.path(target), &mut modules),
                },
            };
            exports.push(Export { name: exported.as_str().into(), target, is_declaration: true });
        }
        // Nobody imports the file by a specifier of a source file, so its exports were not recorded.
        if entry.is_none() {
            exports.extend(declarations.iter().map(|declaration| Export {
                name: declaration.name.clone(),
                target: ExportTarget::Local(declaration.name.clone()),
                is_declaration: true,
            }));
        }
        // The names that a selectorless template uses are not in the lists of the recording.
        let mut imports: Vec<ImportBinding> = Vec::new();
        let scopes = self.golden.part("scopes").iter();
        let scopes = scopes.filter(|(key, scope)| {
            scope["kind"] == "selectorless" && key.split_once('#').is_some_and(|key| key.0 == name)
        });
        for (_, scope) in scopes {
            let lists = [&scope["matcher"], &scope["pipes"]];
            for used in lists.into_iter().filter_map(Json::as_array).flatten() {
                let (local, class) = (text(&used["name"]), used["class"].as_str().unwrap());
                let (file, class) = class.split_once('#').expect("a class has a name");
                if file != name && imports.iter().all(|known| known.local != local) {
                    let module = module_of(self.golden.path(file), &mut modules);
                    let imported = Some(class_name(class).into());
                    let binding = ImportBinding {
                        local,
                        module,
                        imported,
                        is_type_only: false,
                        is_around: false,
                    };
                    imports.push(binding);
                }
            }
        }
        // Types that are not exported, by what refers to them.
        for (_, entry) in classes {
            for parameter in entry["typeParameters"].as_array().into_iter().flatten() {
                let references = parameter["references"].as_object().into_iter().flatten();
                for target in references.filter_map(|(_, target)| target.as_str()) {
                    let Some((file, declared)) = target.split_once('#') else { continue };
                    let declared = declared.split(' ').next().unwrap();
                    let is_known = |known: &Declaration| known.name == declared;
                    if file == name && !declarations.iter().any(is_known) {
                        let kind = DeclarationKind::Type;
                        declarations.push(Declaration { name: declared.into(), kind });
                    }
                }
            }
        }
        declarations.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        for (index, class) in (0..).zip(&mut record.classes) {
            let named = declarations.iter().find(|known| known.name == class.name);
            class.is_top_level =
                named.is_some_and(|known| known.kind == DeclarationKind::Class(index));
        }
        record.modules = modules.into();
        record.imports = imports.into();
        record.exports = exports.into();
        record.declarations = declarations.into();
        record
    }
}

impl<'g> Loader<'g> {
    /// The name by which a file exports something that it declares, if that was recorded.
    fn exported_name(&self, file: &str, target: &str) -> Option<&'g str> {
        let exports = self.golden.part("files").get(file)?["exports"].as_object()?;
        let mut exports = exports.iter();
        exports
            .find(|(_, declared)| declared.as_str() == Some(target))
            .map(|(name, _)| name.as_str())
    }
}

impl File<'_, '_> {
    /// What a reference of the recording leads to: `<file>#<name>`, ` via <specifier>`, ` ambient`.
    fn root(&self, reference: &str) -> Root {
        let mut parts = reference.split(' ');
        let (file, name) = parts.next().unwrap().split_once('#').expect("a class has a name");
        let (via, specifier) = (parts.next(), parts.next());
        if via == Some("ambient") {
            return Root::Global(name.into());
        }
        let classes = self.loader.classes.get(file).map_or(&[][..], Vec::as_slice);
        if file == self.name
            && let Some(index) = classes.iter().position(|(known, _)| *known == name)
        {
            return Root::Class(u32::try_from(index).unwrap());
        }
        let index = classes.iter().position(|(known, _)| *known == name);
        let kind = index.map_or(DeclarationKind::Type, |index| {
            DeclarationKind::Class(u32::try_from(index).unwrap())
        });
        let owner = specifier.filter(|_| via == Some("via"));
        Root::Foreign(Box::new(Foreign {
            origin: ForeignFile {
                file: self.id(file),
                owner: owner.map(|specifier| self.owning_module(specifier)),
            },
            declaration: Declaration { name: class_name(name).into(), kind },
            is_named: true,
        }))
    }

    /// A specifier as a module of the file.
    fn owning_module(&self, specifier: &str) -> OwningModule {
        let mut modules = self.modules.borrow_mut();
        let place = modules.iter().position(|known| *known == specifier);
        let place = place.unwrap_or_else(|| {
            modules.push(specifier.into());
            modules.len() - 1
        });
        OwningModule { from: self.id(self.name), module: u32::try_from(place).unwrap() }
    }

    fn id(&self, file: &str) -> FileId {
        self.project.file(&self.loader.golden.path(file))
    }

    /// A synthetic reference is one of a `forwardRef` or `ModuleWithProviders`. The recording does
    /// not tell them apart, and only the first one can be in any list.
    fn reference(&self, reference: &str, is_forward: bool) -> Value {
        Value::Reference(Box::new(Referenced {
            symbol: SymbolRef::new(self.root(reference)),
            place: Place::new(0, 0),
            named_by: None,
            is_forward: is_forward || reference.ends_with(" synthetic"),
        }))
    }

    /// A reference in a list.
    fn listed(&self, reference: &str, is_forward: bool) -> Value {
        if let Some((class, specifier)) = reference.split_once(" via ")
            && self.owner == Some(specifier)
        {
            return self.reference(class, is_forward);
        }
        self.reference(reference, is_forward)
    }

    fn list(&self, references: &Json, place: Option<Place>) -> Option<Expression> {
        let references = references.as_array()?.iter();
        let value = references.map(|reference| self.listed(reference.as_str().unwrap(), false));
        Some(Expression {
            value: Value::Array(value.collect()),
            place: place.unwrap_or(Place::new(0, 0)),
        })
    }

    fn class(&self, name: &str, entry: &Json) -> ClassRecord {
        let class = place(&entry["span"]).expect("a class has a place").0;
        let directive = entry.get("directive");
        ClassRecord {
            name: class_name(name).into(),
            place: Local(ClassPlace {
                full_start: u32::try_from(entry["pos"].as_u64().unwrap()).unwrap(),
                class,
                name: place(&entry["name"]).map_or(class, |place| place.0),
            }),
            is_top_level: true,
            blocks: Box::default(),
            needs_others: false,
            is_pending: false,
            type_parameters: self.type_parameters(&entry["typeParameters"]),
            base: match directive.and_then(|directive| directive["baseClass"].as_str()) {
                None => BaseClass::None,
                Some("dynamic") => {
                    let nowhere = SourceRange { start: 0, end: 0 };
                    BaseClass::Extends(Value::Dynamic(Local(nowhere)))
                }
                Some(reference) => BaseClass::Extends(self.reference(reference, false)),
            },
            statics: Box::default(),
            directive: directive.map(|directive| Box::new(self.directive(directive))),
            pipe: entry.get("pipe").map(|pipe| {
                Box::new(PipeRecord {
                    name: pipe["name"].as_str().map(Into::into),
                    name_place: place(&pipe["nameExpr"]),
                    is_standalone: flag(&pipe["isStandalone"]),
                    is_pure: match &pipe["isPure"] {
                        Json::String(_) => None,
                        pure => Some(flag(pure)),
                    },
                    decorator: place(&pipe["decorator"]),
                })
            }),
            ng_module: entry.get("ngModule").map(|ng_module| {
                let list = |name, raw| {
                    let place = place(&ng_module[raw]);
                    let is_there = place.is_some() || self.name.ends_with(".d.ts");
                    self.list(&ng_module[name], place).filter(|_| is_there)
                };
                Box::new(NgModuleRecord {
                    declarations: list("declarations", "rawDeclarations"),
                    imports: list("imports", "rawImports"),
                    exports: list("exports", "rawExports"),
                    providers: flag(&ng_module["mayDeclareProviders"])
                        .then(|| Expression { value: Value::Undefined, place: Place::new(0, 0) }),
                    schemas: schemas(&ng_module["schemas"]),
                    is_poisoned: flag(&ng_module["isPoisoned"]),
                    decorator: place(&ng_module["decorator"]),
                    ..NgModuleRecord::default()
                })
            }),
            constructor: Constructor::default(),
            injected: Box::default(),
            injectable: None,
            is_abstract: false,
            is_injectable: false,
            is_compiled: false,
            has_invalid_constructor: false,
            is_undecorated: false,
            errors: Local::default(),
        }
    }

    fn type_parameters(&self, parameters: &Json) -> Box<[TypeParameter]> {
        let parameters = parameters.as_array().into_iter().flatten();
        let parameter = parameters.map(|parameter| {
            let name = parameter["name"].as_str().unwrap();
            let printed = parameter["text"].as_str().unwrap();
            let at = if printed.starts_with("const ") { "const ".len() } else { 0 };
            let bounds = &printed[at + name.len()..];
            let (constraint, default) = match bounds.split_once(" = ") {
                Some((constraint, default)) => (constraint, Some(default)),
                None => (bounds, None),
            };
            let constraint = constraint.strip_prefix(" extends ");
            let references = &parameter["references"];
            TypeParameter {
                name: name.into(),
                modifiers: printed[..at].into(),
                constraint: constraint.map(|text| self.type_text(text, references)),
                default: default.map(|text| self.type_text(text, references)),
            }
        });
        parameter.collect()
    }

    /// A type with the places of the names in it that the recording knows.
    fn type_text(&self, text: &str, references: &Json) -> TypeText {
        let mut holes = Vec::new();
        for (written, target) in references.as_object().into_iter().flatten() {
            let root = match target.as_str() {
                Some("param") => Root::TypeParameter(written.as_str().into()),
                Some(target) => self.root(target),
                None => Root::Global(written.as_str().into()),
            };
            let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            for (at, _) in text.match_indices(written.as_str()) {
                let end = at + written.len();
                if !text[..at].ends_with(is_part) && !text[end..].starts_with(is_part) {
                    let at = Span::new(u32::try_from(at).unwrap(), u32::try_from(end).unwrap());
                    holes.push(TypeHole::Name { at, symbol: SymbolRef::new(root.clone()) });
                }
            }
        }
        holes.sort_by_key(|hole| hole.at().start);
        TypeText { text: text.into(), holes: holes.into(), is_ineligible: text.contains("import(") }
    }

    fn directive(&self, directive: &Json) -> DirectiveRecord {
        let guards = directive["ngTemplateGuards"].as_array().into_iter().flatten();
        DirectiveRecord {
            selector: directive["selector"].as_str().map(Into::into),
            export_as: directive.get("exportAs").map(strings),
            is_standalone: flag(&directive["isStandalone"]),
            is_signal: flag(&directive["isSignal"]),
            is_poisoned: flag(&directive["isPoisoned"]),
            stops_at_component: false,
            open_predicates: Local::default(),
            members: members(directive),
            input_fields_from_metadata_array: strings(
                &directive["inputFieldNamesFromMetadataArray"],
            ),
            queries: strings(&directive["queries"]),
            host_directives: self.host_directives(&directive["hostDirectives"]),
            ng_template_guards: guards
                .map(|guard| TemplateGuard {
                    input_name: text(&guard[0]),
                    kind: match guard[1].as_str() {
                        Some("binding") => GuardKind::Binding,
                        _ => GuardKind::Invocation,
                    },
                })
                .collect(),
            has_ng_template_context_guard: flag(&directive["hasNgTemplateContextGuard"]),
            has_ng_field_directive: flag(&directive["hasNgFieldDirective"]),
            providers: None,
            host: Local(None::<Box<HostBindings>>),
            styles: Local::default(),
            ng_content_selectors: directive
                .get("ngContentSelectors")
                .map(|selectors| NgContentSelectors::Known(strings(selectors))),
            component: flag(&directive["isComponent"]).then(|| Box::new(self.component(directive))),
            decorator: place(&directive["decorator"]),
        }
    }

    fn host_directives(&self, host_directives: &Json) -> Option<Expression> {
        let host_directives = host_directives.as_array()?.iter().map(|host| {
            let is_forward = flag(&host["isForwardReference"]);
            let directive = self.listed(host["directive"].as_str().unwrap(), is_forward);
            let bindings = |name| {
                let bindings = host[name].as_object()?.iter();
                let bindings = bindings.map(|(name, alias)| {
                    Value::String(format!("{name}: {}", alias.as_str().unwrap()).into())
                });
                Some((Name::from(name), Value::Array(bindings.collect())))
            };
            let bindings = [bindings("inputs"), bindings("outputs")].into_iter().flatten();
            Value::Object(
                std::iter::once((Name::from("directive"), directive)).chain(bindings).collect(),
            )
        });
        Some(Expression { value: Value::Array(host_directives.collect()), place: Place::new(0, 0) })
    }

    fn component(&self, component: &Json) -> ComponentRecord {
        let raw_imports = place(&component["rawImports"]);
        let deferred_imports = match component["deferredImportsByBlock"].as_array() {
            Some(blocks) => {
                let block = |block: &Json| (text(&block[0]), self.list(&block[1], None).unwrap());
                Some(DeferredImports::ByBlock {
                    blocks: blocks.iter().map(block).collect(),
                    place: Place::new(0, 0),
                })
            }
            None => self
                .list(&component["deferredImports"], None)
                .map(|list| DeferredImports::List { list, blocks: Local::default() }),
        };
        // What is no list is an error, which the recording only has as poisoned.
        let nothing = raw_imports.map(|place| Expression { value: Value::Array([].into()), place });
        ComponentRecord {
            template: Local(None),
            imports: self.list(&component["imports"], raw_imports).or(nothing),
            deferred_imports,
            kept_deferred_imports: Local::default(),
            core_enum: Local::default(),
            foreign_imports: component.get("foreignImports").map(strings),
            view_providers: None,
            schemas: component.get("schemas").map(schemas),
            animation_trigger_names: component.get("animationTriggerNames").map(|triggers| {
                AnimationTriggerNames {
                    includes_dynamic_animations: flag(&triggers["includesDynamicAnimations"]),
                    static_trigger_names: strings(&triggers["staticTriggerNames"]),
                }
            }),
            preserve_whitespaces: flag(&component["preserveWhitespaces"]),
            interpolation: Local::default(),
            is_selectorless: flag(&component["selectorlessEnabled"]),
            local_referenced_symbols: component.get("localReferencedSymbols").map(strings),
        }
    }
}

fn members(directive: &Json) -> InheritedMembers {
    let list = |name: &str| directive[name].as_array().into_iter().flatten();
    InheritedMembers {
        inputs: list("inputs")
            .map(|input| InputRecord {
                class_property_name: text(&input["class"]),
                binding_property_name: text(&input["binding"]),
                required: flag(&input["required"]),
                is_signal: flag(&input["signal"]),
                transform: None,
            })
            .collect(),
        outputs: list("outputs")
            .map(|output| OutputRecord {
                class_property_name: text(&output[0]),
                binding_property_name: text(&output[1]),
            })
            .collect(),
        is_structural: flag(&directive["isStructural"]),
        coerced_input_fields: strings(&directive["coercedInputFields"]),
        restricted_input_fields: strings(&directive["restrictedInputFields"]),
        string_literal_input_fields: strings(&directive["stringLiteralInputFields"]),
        undeclared_input_fields: strings(&directive["undeclaredInputFields"]),
        public_methods: strings(&directive["publicMethods"]),
    }
}
