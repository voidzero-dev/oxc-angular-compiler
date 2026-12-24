//! A class and its decorators.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::SourceRange;

use super::{DirectiveRecord, Expression, Local, Name, Place, TypeParameter, Value};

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
    /// Whether some of its metadata is [`Value::Pending`] or missing, because it is computed with
    /// a value of another file, such as an imported constant in the `selector`.
    /// [`Project::class`](crate::project::Project::class) then returns a record that
    /// [`complete_class`](crate::sources::complete_class) made.
    pub is_pending: bool,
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
    /// Whether it can be injected: `@Injectable`, or another decorator that makes it so.
    pub is_injectable: bool,
    /// Whether it has members with Angular's decorators, but no decorator itself. That is an error,
    /// and the class has no metadata: what extends it is dynamic.
    pub is_undecorated: bool,
    /// The errors in its decorators and members that its file decides, in the order of upstream's
    /// handlers. Those in lists of classes are found by the [registry](crate::registry), and those
    /// in the template by type checking. An error that upstream stops at is the last one, and the
    /// class has no metadata then.
    pub errors: Local<Box<[ClassError]>>,
}

/// An error in a class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassError {
    /// The code as upstream's `ErrorCode` has it, such as 1010.
    pub code: u32,
    /// Where it is.
    pub place: Place,
    /// The message. The lines of a chain are each indented by two spaces more than the one before.
    pub message: Box<str>,
    /// What explains it, in the same file.
    pub related: Box<[(Place, Box<str>)]>,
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

/// A static member of a class.
#[derive(Clone, Debug, PartialEq)]
pub enum StaticMember {
    /// The value of a property.
    Property(Value),
    /// What a method returns, like [`FunctionRecord::returns`](super::FunctionRecord::returns).
    Method(Value),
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
