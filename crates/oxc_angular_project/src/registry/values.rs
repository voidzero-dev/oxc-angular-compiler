//! What the values of metadata are once those of other files are known.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`:
//! what it does when an expression leads into another file. The part inside of a file is done when
//! its record is made, see [`Value`].
//!
//! Upstream evaluates an expression with a context: the module by which the file is known that has
//! it (`absoluteModuleName`). An import by an absolute specifier replaces it, any other keeps it.
//! Here that is the [`Owner`] that goes along.

use oxc_angular_binder::offsets::SourceRange;

use crate::ids::{ClassId, FileId};
use crate::project::{Project, SymbolKind};
use crate::record::{DeclarationKind, Name, Referenced, Root, StaticMember, Value};
use crate::reference::{Owner, Reference};
use crate::sources::values::is_pending;
use crate::sources::{is_circular, needs_itself, needs_others};

/// How many values of other files are followed, each from the one before.
const MAX_DEPTH: usize = 500;

/// How many values are looked at for one. Lists that have another one twice, and so on, would
/// become too large for the memory.
const MAX_STEPS: u32 = 1 << 18;

/// A value without anything that another file decides (`ResolvedValue`).
#[derive(Clone, Debug)]
pub(super) enum Resolved<'p> {
    /// A class.
    Class(Reference<'p>),
    /// Something else with a declaration: a function, or a variable whose type is no value.
    Declaration {
        /// Its name.
        name: &'p str,
    },
    /// An array.
    List(Vec<Self>),
    /// An object, or the exports of a module.
    Object(Vec<(&'p str, Self)>),
    /// What a function of the type `ModuleWithProviders<T>` returns: the NgModule, with the call.
    ModuleWithProviders(Box<Self>, Option<(FileId, SourceRange)>),
    /// A string.
    String(&'p str),
    /// Another value, by the name of its type (`describeResolvedType`).
    Other(&'p str),
    /// An expression that cannot be evaluated (`DynamicValue`), with where it is.
    Dynamic(Option<(FileId, SourceRange)>),
    /// An expression that needs itself, see [`Value::Circular`].
    Circular,
}

/// What a call of a function of the type `ModuleWithProviders<T>` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModulesWithProviders {
    /// Nothing that is known.
    Unknown,
    /// [`Resolved::ModuleWithProviders`]: in `imports` and `exports`, for which upstream has a
    /// `ForeignFunctionResolver`.
    Known,
    /// The NgModule: in the type of an NgModule of a declaration file, where it is
    /// `ReturnType<typeof forRoot>` (`ForeignTypeResolver`).
    Type,
}

/// Evaluates the values of a list. It keeps the files that it looks into.
pub(super) struct Evaluator<'p> {
    project: &'p Project,
    /// What the calls in the list are.
    pub modules_with_providers: ModulesWithProviders,
    /// The files whose records were used.
    files: Vec<FileId>,
    /// The values of other declarations that are being evaluated.
    path: Vec<&'p Value>,
    /// Whether the value that is being evaluated needs itself.
    is_circular: bool,
    /// How many more values can be looked at.
    steps: u32,
}

impl<'p> Evaluator<'p> {
    pub fn new(project: &'p Project) -> Self {
        let modules_with_providers = ModulesWithProviders::Unknown;
        let (files, path) = (Vec::new(), Vec::new());
        Self { project, modules_with_providers, files, path, is_circular: false, steps: MAX_STEPS }
    }

    /// The files whose records were used, with that of the list, sorted.
    pub fn into_files(mut self, file: FileId) -> Vec<FileId> {
        self.files.push(file);
        self.files.sort_unstable();
        self.files.dedup();
        self.files
    }

    /// Evaluates a value of a file. `owner` is the module by which the file is known.
    pub fn evaluate(&mut self, file: FileId, value: &'p Value, owner: Owner<'p>) -> Resolved<'p> {
        (self.is_circular, self.steps) = (false, MAX_STEPS);
        let value = self.visit(file, value, owner);
        match value {
            _ if self.is_circular => Resolved::Circular,
            _ if self.steps == 0 => Resolved::Dynamic(None),
            value => value,
        }
    }

    fn visit(&mut self, file: FileId, value: &'p Value, owner: Owner<'p>) -> Resolved<'p> {
        self.steps = self.steps.saturating_sub(1);
        match value {
            // Each part of it can need itself several times.
            _ if self.is_circular || self.steps == 0 => Resolved::Dynamic(None),
            Value::Null => Resolved::Other("null"),
            Value::Undefined => Resolved::Other("undefined"),
            Value::Boolean(_) => Resolved::Other("boolean"),
            Value::Number(_) => Resolved::Other("number"),
            Value::String(text) => Resolved::String(text),
            Value::EnumMember { of, .. } => Resolved::Other(of),
            Value::Array(values) => {
                let mut list = Vec::with_capacity(values.len());
                for value in values {
                    let Value::Spread(spread) = value else {
                        list.push(self.visit(file, value, owner));
                        continue;
                    };
                    match self.visit(file, &spread.value, owner) {
                        Resolved::List(values) => list.extend(values),
                        _ => list.push(Resolved::Dynamic(Some((file, spread.place.0)))),
                    }
                }
                Resolved::List(list)
            }
            Value::Object(entries) => Resolved::Object(
                entries
                    .iter()
                    .map(|(name, value)| (name.as_str(), self.visit(file, value, owner)))
                    .collect(),
            ),
            Value::Reference(referenced) => self.reference(file, referenced, owner),
            Value::Call(called) => self.call(file, called, owner),
            Value::ModuleWithProviders(ng_module) => {
                self.module_with_providers(file, ng_module, owner)
            }
            Value::Spread(_) | Value::Pending => Resolved::Dynamic(None),
            Value::Dynamic(place) => Resolved::Dynamic(Some((file, place.0))),
            Value::Circular => self.never_ends(),
        }
    }

    #[cold]
    fn never_ends(&mut self) -> Resolved<'p> {
        self.is_circular = true;
        Resolved::Dynamic(None)
    }

    /// Evaluates a name (`visitIdentifier`, `visitPropertyAccessExpression`, `visitTypeQuery`).
    fn reference(
        &mut self,
        file: FileId,
        referenced: &'p Referenced,
        owner: Owner<'p>,
    ) -> Resolved<'p> {
        let place = (file, referenced.place.0);
        let unknown = Resolved::Dynamic(Some(place));
        let files = &mut self.files;
        let resolved =
            self.project.resolve_with(file, &referenced.symbol, &mut |file| files.push(file));
        let Some((symbol, rest)) = resolved else { return unknown };
        // `joinModuleContext`
        let known_by = if symbol.owner == Owner::None { owner } else { symbol.owner };
        let mut value = match symbol.kind {
            SymbolKind::Class(class) => {
                Resolved::Class(Reference { owner: known_by, ..Reference::to(class) })
            }
            SymbolKind::Declaration(declaration) => match &declaration.kind {
                DeclarationKind::Variable(value)
                    if self.is_pending_circle(file, value, referenced) =>
                {
                    self.never_ends()
                }
                DeclarationKind::Variable(value) => {
                    match self.nested(symbol.file, value, known_by) {
                        // A constant with a type that is no value is a reference to itself.
                        Resolved::Dynamic(_) if self.is_declaration_file(symbol.file) => {
                            Resolved::Declaration { name: &declaration.name }
                        }
                        value => value,
                    }
                }
                DeclarationKind::Enum(members)
                    if is_circular(members)
                        || needs_others(members)
                            && needs_itself(self.project, file, &referenced.symbol) =>
                {
                    self.never_ends()
                }
                DeclarationKind::Enum(_) if !rest.is_empty() => {
                    return Resolved::Other(&declaration.name);
                }
                _ => Resolved::Declaration { name: &declaration.name },
            },
            // `accessHelper`: the value of a static property keeps the module of the access.
            SymbolKind::Member(_, StaticMember::Property(value))
                if self.is_pending_circle(file, value, referenced) =>
            {
                self.never_ends()
            }
            SymbolKind::Member(_, StaticMember::Property(value)) => {
                self.nested(symbol.file, value, owner)
            }
            SymbolKind::Member(_, StaticMember::Method(_)) => Resolved::Declaration {
                name: referenced.symbol.path.last().map_or("", Name::as_str),
            },
            SymbolKind::Module => Resolved::Object(Vec::new()),
            SymbolKind::Global(_) => return unknown,
        };
        for name in rest {
            value = self.member(value, name, owner);
        }
        if let Resolved::Class(class) = &mut value {
            if !class.is_synthetic && referenced.symbol.path.is_empty() {
                class.place = Some(place);
                if let Some(name) = self.identifier(file, &referenced.symbol.root) {
                    class.identifiers.push((file, name));
                }
            }
            class.is_synthetic |= referenced.is_forward;
        }
        match value {
            // `DynamicValue.fromDynamicInput`
            Resolved::Dynamic(_) => unknown,
            value => value,
        }
    }

    /// A member of a value (`accessHelper`).
    fn member(&mut self, value: Resolved<'p>, name: &'p Name, owner: Owner<'p>) -> Resolved<'p> {
        match value {
            Resolved::Object(entries) => {
                let entry = entries.into_iter().rev().find(|(key, _)| *key == name.as_str());
                entry.map_or(Resolved::Other("undefined"), |(_, value)| value)
            }
            Resolved::Class(class) => {
                let statics = &self.project.class(class.class).statics;
                match statics.iter().find(|(known, _)| known == name) {
                    Some((_, StaticMember::Property(value))) => {
                        self.nested(class.class.file, value, owner)
                    }
                    Some((_, StaticMember::Method(_))) => Resolved::Declaration { name },
                    None => Resolved::Other("undefined"),
                }
            }
            _ => Resolved::Dynamic(None),
        }
    }

    /// Evaluates a call without arguments that matter (`visitCallExpression`).
    fn call(&mut self, file: FileId, called: &'p Referenced, owner: Owner<'p>) -> Resolved<'p> {
        let place = Some((file, called.place.0));
        let files = &mut self.files;
        let resolved =
            self.project.resolve_with(file, &called.symbol, &mut |file| files.push(file));
        let returned = resolved.filter(|(_, rest)| rest.is_empty()).and_then(|(symbol, _)| {
            let returned = match symbol.kind {
                SymbolKind::Declaration(declaration) => match &declaration.kind {
                    DeclarationKind::Function(function) => &function.returns,
                    _ => return None,
                },
                SymbolKind::Member(_, StaticMember::Method(returned)) => returned,
                _ => return None,
            };
            Some((symbol, returned))
        });
        let Some((symbol, returned)) = returned else {
            // Upstream has the value of what is called before it finds that it is no function.
            self.reference(file, called, owner);
            return Resolved::Dynamic(place);
        };
        // Only what a function without a body returns is known by the module of the function.
        let is_foreign = self.modules_with_providers == ModulesWithProviders::Known
            && self.is_declaration_file(symbol.file);
        let owner = if is_foreign && symbol.owner != Owner::None { symbol.owner } else { owner };
        match self.nested(symbol.file, returned, owner) {
            Resolved::ModuleWithProviders(ng_module, _) => {
                Resolved::ModuleWithProviders(ng_module, place)
            }
            Resolved::Dynamic(_) => Resolved::Dynamic(place),
            value => value,
        }
    }

    /// The NgModule of a `ModuleWithProviders` (`createModuleWithProvidersResolver`).
    fn module_with_providers(
        &mut self,
        file: FileId,
        ng_module: &'p Referenced,
        owner: Owner<'p>,
    ) -> Resolved<'p> {
        let place = Some((file, ng_module.place.0));
        match self.modules_with_providers {
            ModulesWithProviders::Unknown => Resolved::Dynamic(place),
            ModulesWithProviders::Type => self.reference(file, ng_module, owner),
            // Only a type of a declaration file can be `import("module").X` (`typeNodeToValueExpr`).
            ModulesWithProviders::Known if self.is_type_import(file, &ng_module.symbol.root) => {
                Resolved::Dynamic(place)
            }
            ModulesWithProviders::Known => {
                let mut value = self.reference(file, ng_module, owner);
                if let Resolved::Class(class) = &mut value {
                    class.is_synthetic = true;
                }
                Resolved::ModuleWithProviders(Box::new(value), place)
            }
        }
    }

    /// Whether a value that is computed with values of other files needs itself.
    fn is_pending_circle(&self, file: FileId, value: &Value, referenced: &Referenced) -> bool {
        is_pending(value) && needs_itself(self.project, file, &referenced.symbol)
    }

    /// Evaluates the value of a declaration that a name leads to.
    fn nested(&mut self, file: FileId, value: &'p Value, owner: Owner<'p>) -> Resolved<'p> {
        // So many files are too many for the stack of upstream too.
        if self.path.len() == MAX_DEPTH || self.path.iter().any(|known| std::ptr::eq(*known, value))
        {
            return self.never_ends();
        }
        self.path.push(value);
        let value = self.visit(file, value, owner);
        self.path.pop();
        value
    }

    /// The name that a file has for something, if it has one.
    fn identifier(&self, file: FileId, root: &'p Root) -> Option<&'p str> {
        match root {
            Root::Class(index) => {
                Some(&self.project.incomplete_class(ClassId { file, index: *index }).name)
            }
            Root::Declaration(name) => Some(name),
            Root::Import(index) => {
                let import = self.project.record(file)?.imports.get(*index as usize)?;
                Some(&*import.local).filter(|name| !name.is_empty())
            }
            Root::Global(_) | Root::TypeParameter(_) | Root::Foreign { .. } => None,
        }
    }

    fn is_type_import(&self, file: FileId, root: &'p Root) -> bool {
        matches!(root, Root::Import(_)) && self.identifier(file, root).is_none()
    }

    fn is_declaration_file(&self, file: FileId) -> bool {
        self.project.record(file).is_some_and(|file| file.is_declaration_file)
    }
}

impl Resolved<'_> {
    /// The type of the value for an error (`describeResolvedType`). Of the values in it `depth`
    /// levels are described.
    pub fn describe(&self, project: &Project, depth: u32) -> String {
        match self {
            Self::Class(class) => project.incomplete_class(class.class).name.to_string(),
            Self::Declaration { name } | Self::Other(name) => (*name).to_owned(),
            Self::List(_) if depth == 0 => "Array".to_owned(),
            Self::List(values) => {
                let values = values.iter().map(|value| value.describe(project, depth - 1));
                format!("[{}]", values.collect::<Vec<_>>().join(", "))
            }
            Self::Object(_) if depth == 0 => "object".to_owned(),
            Self::Object(entries) if entries.is_empty() => "{}".to_owned(),
            Self::Object(entries) => {
                let entries = entries.iter().map(|(name, value)| {
                    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
                    let value = value.describe(project, depth - 1);
                    if !name.is_empty() && name.chars().all(is_plain) {
                        format!("{name}: {value}")
                    } else {
                        format!("'{}': {value}", name.replace('\'', "\\'"))
                    }
                });
                format!("{{ {} }}", entries.collect::<Vec<_>>().join("; "))
            }
            Self::ModuleWithProviders(..) => "unknown".to_owned(),
            Self::String(_) => "string".to_owned(),
            Self::Dynamic(_) | Self::Circular => "(not statically analyzable)".to_owned(),
        }
    }
}
