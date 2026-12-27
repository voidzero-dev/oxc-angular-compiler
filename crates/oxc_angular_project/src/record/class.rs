//! A class and its decorators.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::parser::MAX_CALL_STACK_ERROR;

use super::{
    DirectiveRecord, Expression, FunctionRecord, Local, Name, Place, SymbolRef, TypeParameter,
    Value,
};
use crate::diagnostics::UNKNOWN_ERROR_CODE;
use crate::ids::FileId;

/// A class of a source file or declaration file.
///
/// The metadata of a declaration file is that of its `ɵcmp`, `ɵdir`, `ɵpipe` and `ɵmod` members, and
/// has no expressions to report errors at.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassRecord {
    /// Its name.
    pub name: Name,
    /// Where it is.
    pub place: Local<ClassPlace>,
    /// Whether it is declared at the top level of the file. Another one has no name outside, and
    /// can have the name of a class that has.
    pub is_top_level: bool,
    /// The blocks of the file that it is in, as numbers. The innermost comes first.
    pub blocks: Box<[u32]>,
    /// Whether some of its metadata is missing because it needs a value of another file, such as an
    /// imported constant in the `selector`. A list of classes keeps such a value open and does not
    /// make a class pending.
    /// [`Project::class`](crate::project::Project::class) then returns a record that
    /// [`complete_class`](crate::sources::complete_class) made.
    pub is_pending: bool,
    /// Whether its metadata is an error unless other files have what it uses: an enum of
    /// `@angular/core`, or the type that a transform takes.
    pub needs_others: bool,
    /// Its type parameters.
    pub type_parameters: Box<[TypeParameter]>,
    /// What it extends.
    pub base: BaseClass,
    /// The static members that metadata can use, such as `forRoot`.
    pub statics: Box<[(Name, StaticMember)]>,
    /// The metadata of a `@Directive` or `@Component`. It is not there if the decorator or a member
    /// has an error that upstream stops at (`FatalDiagnosticError`). The same is true of the others.
    pub directive: Option<Box<DirectiveRecord>>,
    /// The metadata of a `@Pipe`.
    pub pipe: Option<Box<PipeRecord>>,
    /// The metadata of an `@NgModule`.
    pub ng_module: Option<Box<NgModuleRecord>>,
    /// What its `@Service` or `@Injectable` says. A class can have one of these together with
    /// another decorator, and upstream reads each by itself.
    pub injectable: Option<Box<InjectableRecord>>,
    /// Whether it is abstract.
    pub is_abstract: bool,
    /// The constructor.
    pub constructor: Constructor,
    /// The types of other files that its constructor injects by, if somebody needs to know whether
    /// they have a value, see [`InjectedType`].
    pub injected: Box<[InjectedType]>,
    /// Whether it has a decorator that lets it be injected, and no error that upstream stops at
    /// (`InjectableClassRegistry.registerInjectable`).
    pub is_injectable: bool,
    /// Whether it has a static field that the compiler gives to such a class
    /// (`hasInjectableFields`). Then it can be injected, whatever is wrong with its decorator.
    pub is_compiled: bool,
    /// Whether it can be injected, but for a parameter of its constructor that says nothing to
    /// inject (`ctorDeps` is `invalid`). Only with `strictInjectionParameters`.
    pub has_invalid_constructor: bool,
    /// Whether it has members with Angular's decorators, but no decorator itself. That is an error,
    /// and the class has no metadata: what extends it is dynamic.
    pub is_undecorated: bool,
    /// The errors in its decorators and members that its file decides, in the order of upstream's
    /// handlers. Those in lists of classes are found by the [registry](crate::registry), and those
    /// in the template by type checking. An error that upstream stops at is the last one, and the
    /// class has no metadata then.
    pub errors: Local<Box<[ClassError]>>,
}

impl ClassRecord {
    /// Makes it a class with an expression that needs itself. Upstream overflows its stack there,
    /// and has nothing else to say.
    pub(crate) fn set_circular(&mut self, place: Place) {
        self.directive = None;
        self.pipe = None;
        self.ng_module = None;
        self.injectable = None;
        self.is_injectable = false;
        self.is_compiled = false;
        self.is_pending = false;
        self.errors = Local(Box::new([ClassError {
            code: UNKNOWN_ERROR_CODE,
            is_warning: false,
            file: None,
            place,
            message: MAX_CALL_STACK_ERROR.into(),
            related: Box::default(),
            value: None,
        }]));
    }

    /// Whether the decorator that makes it a directive, component, pipe or NgModule needs a value
    /// for each parameter of the constructor. A directive without a selector is for others to
    /// extend, and can have any (`extractDirectiveMetadata`).
    pub(crate) fn stops_at_missing_token(&self) -> bool {
        let directive = self.directive.as_ref();
        self.pipe.is_some()
            || self.ng_module.is_some()
            || directive.is_some_and(|directive| directive.selector.is_some())
    }
}

/// What the handlers of `@Service` and `@Injectable` read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InjectableRecord {
    /// Whether it is a `@Service`. Its constructor cannot have parameters.
    pub is_service: bool,
    /// Whether it is an `@Injectable` that can be injected.
    pub is_registered: bool,
    /// Whether it is then created with its constructor (`requiresValidCtor`).
    pub needs_constructor: bool,
    /// Their errors. They are not in [`ClassRecord::errors`].
    pub errors: Local<Box<[ClassError]>>,
}

/// An error in a class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassError {
    /// The code as upstream's `ErrorCode` has it, such as 1010. Or
    /// [`UNKNOWN_ERROR_CODE`](crate::diagnostics::UNKNOWN_ERROR_CODE).
    pub code: u32,
    /// Whether it is only a warning.
    pub is_warning: bool,
    /// The file, if it is another one than that of the class.
    pub file: Option<FileId>,
    /// Where it is.
    pub place: Place,
    /// The message. The lines of a chain are each indented by two spaces more than the one before.
    pub message: Box<str>,
    /// What explains it.
    pub related: Box<[RelatedError]>,
    /// The value that it is about, if it is about one. Then the expression is evaluated again for
    /// the diagnostic, which says what the value is and why.
    pub value: Option<Box<WrongValue>>,
}

/// The value that a [`ClassError`] is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrongValue {
    /// The expression that has it.
    pub expression: Place,
    /// The indices and keys that lead to it in the value of the expression.
    pub path: Box<[Name]>,
    /// Whether the error is where the value comes from, which can be another file.
    pub is_at_value: bool,
}

/// Something that explains a [`ClassError`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedError {
    /// The file, if it is another one than that of the class.
    pub file: Option<FileId>,
    /// Where it is.
    pub place: Place,
    /// The message.
    pub message: Box<str>,
}

/// The type of a parameter of a constructor that has to be a class, or something else with a value:
/// it is imported, and no decorator of the parameter says what to inject.
///
/// If it is not, upstream mostly stops at the class (`PARAM_MISSING_TOKEN`). The file of the class
/// does not say so, and [`Project::class`](crate::project::Project::class) looks at the others.
#[derive(Clone, Debug, PartialEq)]
pub struct InjectedType {
    /// The type.
    pub symbol: SymbolRef,
    /// Where the type is.
    pub place: Local<Place>,
    /// The name of the parameter, or its number if it is a pattern, and where it is.
    pub parameter: Local<(Name, Place)>,
}

/// Where a class is.
#[derive(Clone, Copy, Debug)]
pub struct ClassPlace {
    /// Where the class starts with the comments and spaces before it (`node.pos`). Upstream names
    /// an inline block after it.
    pub full_start: u32,
    /// The class, from its first decorator or modifier (`getStart()`, `getEnd()`). An inline type
    /// constructor is written before the last unit, and an inline block after it.
    pub class: SourceRange,
    /// The name. It identifies the class in a check file.
    pub name: SourceRange,
}

/// What a class extends.
#[derive(Clone, Debug, PartialEq)]
pub enum BaseClass {
    /// Nothing.
    None,
    /// What an expression is. If this is no class, the base class is dynamic.
    Extends(Value),
}

/// What a class says about its constructor. Overloads of a source file do not count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Constructor {
    /// It has none of its own.
    #[default]
    Inherited,
    /// It has one without parameters.
    Empty,
    /// It has one with parameters, which must be injected.
    WithParameters,
}

/// A static member of a class.
#[derive(Clone, Debug, PartialEq)]
pub enum StaticMember {
    /// The value of a property.
    Property(Value),
    /// A method.
    Method(Box<FunctionRecord>),
    /// Something without a value: an accessor, or a property without an initializer
    /// (`accessHelper` makes a reference to it).
    Declared,
}

/// The metadata of a pipe (`PipeMeta`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipeRecord {
    /// The name in templates, unless it has none.
    pub name: Option<Name>,
    /// The expression of the name.
    pub name_place: Option<Place>,
    /// Whether it is standalone.
    pub is_standalone: bool,
    /// Whether it is pure. A declaration file does not say so.
    pub is_pure: Option<bool>,
    /// The decorator.
    pub decorator: Option<Place>,
}

/// The metadata of an NgModule (`NgModuleMeta`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NgModuleRecord {
    /// `declarations`.
    pub declarations: Option<Expression>,
    /// `imports`.
    pub imports: Option<Expression>,
    /// `exports`.
    pub exports: Option<Expression>,
    /// `bootstrap`.
    pub bootstrap: Option<Expression>,
    /// `providers`.
    pub providers: Option<Expression>,
    /// `schemas`.
    pub schemas: Box<[SchemaMetadata]>,
    /// Whether its `exports` cannot be read. Only for a declaration file, see
    /// [`ClassList::has_errors`](crate::registry::ClassList::has_errors).
    pub is_poisoned: bool,
    /// The decorator.
    pub decorator: Option<Place>,
}
