//! What releases of Angular changed about the diagnostics of ngtsc.
//!
//! These crates port the newest version. A [`Change`] is something that a version before does in
//! another way; each says since when it is as it is now.

use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::ast::r3::R3LetDeclaration;
use oxc_angular_compiler::component::Prerelease;
use oxc_span::Span;

const fn release(major: u32, minor: u32, patch: u32) -> AngularVersion {
    AngularVersion::new(major, minor, patch)
}

const fn next(major: u32, minor: u32, number: u32) -> AngularVersion {
    AngularVersion { major, minor, patch: 0, prerelease: Some(Prerelease::Next(number)) }
}

const fn rc(major: u32, minor: u32, number: u32) -> AngularVersion {
    AngularVersion { major, minor, patch: 0, prerelease: Some(Prerelease::Rc(number)) }
}

macro_rules! changes {
    ($($(#[$doc:meta])* $name:ident: $($since:expr),+;)*) => {
        /// Something that ngtsc does since some version.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Change {
            $($(#[$doc])* $name,)*
        }

        impl Change {
            /// All of them, in the order of the declaration.
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            /// The first releases with the change: one for each release line that it was brought
            /// back to, and that of the version that it was made for.
            pub const fn since(self) -> &'static [AngularVersion] {
                match self {
                    $(Self::$name => const { &[$($since),+] },)*
                }
            }
        }
    };
}

changes! {
    // Options.

    /// Only TypeScript 6 can compile the version (8fe025f51).
    TypeScript6: next(22, 0, 7);
    /// `strictTemplates` is on by default (f3c471e0d).
    StrictTemplates: next(22, 0, 5);
    /// There is no `fullTemplateTypeCheck`, which checks more than nothing without
    /// `strictTemplates` (f3c471e0d).
    NoFullTemplateTypeCheck: next(22, 0, 5);
    /// `emitDeclarationOnly` is an error (be7110342).
    RejectsEmitDeclarationOnly: next(21, 0, 0);
    /// Options of TypeScript among `angularCompilerOptions` do not decide which files `include` leads
    /// to (fe9ebf5bf).
    FilesWithoutAngularOptions: release(22, 2, 1);
    /// There is `typeCheckHostBindings` (1971e57a4).
    HostBindingTypeCheck: next(20, 0, 3);
    /// `typeCheckHostBindings` is on by default (0571b335b).
    HostBindingTypeCheckByDefault: next(21, 0, 3);

    // Links and texts.

    /// Links lead to `next.angular.dev` in every published version, as `DOC_PAGE_BASE_URL` takes a
    /// published version for the one in development (0aaadafc5).
    NextDocumentation: release(21, 0, 9), release(21, 1, 0);
    /// A missing pipe of `@angular/common` is named with its class (ed5062a91).
    PipeSuggestions: release(20, 0, 5), next(20, 1, 3);
    /// NG8008 is at the name of the tag, not at the whole start tag (f233f7420).
    TagNamesOfMissingInputs: release(20, 3, 10), rc(21, 0, 1);
    /// NG1010 is at the wrong element of `imports`, not at the whole list (29eded645).
    ElementsOfWrongImports: release(19, 2, 3), next(20, 0, 3);
    /// NG1010 is in `imports`, and at the wrong element of a list in it too (106ba6365).
    ElementsOfNestedImports: release(21, 0, 7), rc(21, 1, 0);
    /// NG8007 tells directives from components (8217ef9b2).
    DirectivesInTwoWayBindings: release(21, 2, 3), next(22, 0, 2);
    /// `deferredImports` can be given for each block, and errors name the directive (b06ff7537).
    DeferredImportsByBlock: next(22, 2, 4);
    /// NG8022 is also about two-way bindings (c819880b9).
    TwoWayBindingsOfFormFields: release(22, 1, 3), next(22, 2, 3);
    /// NG8011 advises `ngProjectAs` (08d41a9e9).
    ContentProjectionByAttribute: rc(22, 3, 0);
    /// Most errors with a guide link to it. The codes of those have a sign since then, from which
    /// `ngErrorCode` made `-99` before (45ebb127e).
    GuideLinks: release(22, 1, 3), next(22, 2, 3);
    /// And NG8011 has one.
    GuideOfContentProjection: release(22, 2, 1), next(22, 3, 0);
    /// NG8022 has a guide (36f3bfab9).
    FormFieldGuide: rc(22, 3, 0);
    /// A name that a template cannot read is looked for in the file and the globals (d23638457).
    SymbolsToExpose: release(22, 3, 4), next(22, 4, 2);
    /// Extended diagnostics start with their code and link to their guide (66b472e2b).
    ExtendedDiagnosticLinks: release(21, 1, 6), release(21, 2, 0);
    /// Extended diagnostics do not start with their code any more (0c5cca61a).
    NoCodesInMessages: release(22, 3, 0);

    // Extended diagnostics.

    /// NG8108 (5b20bab96).
    SkipHydrationNotStatic: rc(19, 2, 0);
    /// NG8114 (bec1610da).
    UnparenthesizedNullishCoalescing: next(20, 0, 3);
    /// NG8115 (7a971766d).
    UninvokedTrackFunction: next(20, 0, 6);
    /// NG8116 (c889382a2).
    MissingStructuralDirective: next(20, 0, 9);
    /// Before, extended diagnostics that ask for a type are not there for a class in a function or a
    /// namespace: its block is only looked for at the top level of the file (c889382a2).
    NestedBlocks: next(20, 0, 9);
    /// NG8117 (5abfe4a89).
    UninvokedFunctionInTextInterpolation: next(20, 2, 2);
    /// NG8021 (563dbd998).
    DeferTriggerMisconfiguration: next(21, 0, 8);
    /// NG8119 (1f1d4d1b8).
    NumericCssPropertyRequiresUnit: next(22, 3, 3);
    /// NG8102, NG8107, NG8115 and NG8117 are gone (672b9dcfc, e150abb57, 19c56bd3f, 13627163f).
    RemovesTemplateChecks: rc(22, 3, 0);
    /// NG8111 only reports arrow functions (e8ce5791f).
    NoFunctionInEventBinding: release(22, 3, 2);

    /// NG8102 and NG8107 look into the attributes of structural directives (d03970f9d).
    ChecksInStructuralAttributes: next(21, 0, 8);
    /// NG8107 is not about indexed accesses without `noUncheckedIndexedAccess` (7e8e31086).
    OptionalChainsOfIndexedAccess: release(20, 3, 2), next(21, 0, 5);
    /// Nor are NG8102 and NG8107 about what follows an indexed access (9090a758b).
    NullishChecksFollowIndexedAccess: release(22, 1, 7), rc(22, 2, 0);
    /// NG8109 looks through `!` (b7ab5fa25).
    NegatedSignals: next(20, 1, 1);
    /// NG8109 looks into `@if` and `@switch` (8e8a3fe8c).
    SignalsInControlFlow: rc(20, 3, 0), next(21, 0, 3);
    /// NG8109 leaves out the inputs of the directives of a node, not those that have the name of an
    /// input of any directive in the template (0a60e355e).
    SignalsOfInputsWithSameName: release(20, 3, 1), next(21, 0, 4);
    /// NG8109 looks into `a ? b : c`, `a!` and `(a)` in bindings (eac363e92).
    SignalsInNestedExpressions: release(22, 0, 6), next(22, 1, 5);
    /// NG8109 is also about `@let` and variables (faafd18a4).
    SignalAliases: release(22, 1, 5), next(22, 2, 5);
    /// NG8115 is not about callable objects without parameters (f0a271c7b).
    CallableTrackObjects: release(22, 1, 6), next(22, 2, 6);
    /// NG8116 asks for a directive with the attribute in its selector, not for any (1f389b8b9).
    MissingStructuralDirectiveByName: next(21, 0, 9);
    /// The options of a `viewport` trigger are checked, and errors about triggers without a
    /// reference say so (e2367c885).
    DeferTriggerOptions: next(21, 0, 8);
    /// NG8021 is also about `prefetch` triggers alone (7f9450219).
    PrefetchWithoutMainTrigger: next(22, 0, 7);
    /// NG8021 compares the timeouts of `idle` (b19fda0b1).
    IdlePrefetchTriggers: next(22, 0, 7);
    /// NG8021 compares the options of `viewport`, and triggers without a reference (8edcf4176).
    PrefetchTriggerOptions: next(22, 0, 4);
    /// NG8021 compares the expressions of `when` (6a654fc6b).
    PrefetchWhenExpressions: release(22, 3, 2);

    // Forms.

    /// `[field]` of signal forms has the type of the field (6b51fc3e9).
    SignalForms: rc(21, 0, 1);
    /// The directive is called `FormField`, for `[formField]` (2d85ae581).
    FormFieldDirective: release(21, 0, 7), rc(21, 1, 0);
    /// And not `Field` any more, for `[field]` (5671f2cc0).
    NoFieldDirective: release(21, 0, 9), release(21, 1, 0);
    /// The value of a number input can be `null` (30f091475).
    NullInNumberInputs: rc(21, 2, 0);
    /// `min` and `max` can be bound on inputs for dates (1f30aacbe).
    LimitsOfDateInputs: next(22, 0, 11);
    /// The value of a text input can be a number too (41b1410cb).
    NumbersInTextInputs: next(22, 0, 5);

    // Expressions.

    /// The place of `a as any` in a block is that of `a`, and not where it starts (921814034).
    PlacesInCasts: next(22, 0, 7);
    /// The spans of `typeof a` and `void a` are not those of `a` (3a56c1367).
    SpansOfTypeofAndVoid: release(21, 0, 7), rc(21, 1, 0);
    /// The parser keeps parentheses (d4cfeb0a8).
    ParenthesizedExpressions: next(20, 0, 2);
    /// What follows an escape in a host binding is at the text of the string, not at the whole
    /// string (63ac1bd2f).
    EscapesInHostBindings: next(22, 0, 5);

    // The schema of the DOM.

    /// `<selectedcontent>`.
    SelectedContentElement: next(20, 0, 5);
    /// `<search>`.
    SearchElement: release(19, 2, 7), next(20, 0, 7);
    /// `[onclick]` and the like are errors in the type check too (5b421c61c).
    EventPropertyErrors: release(20, 3, 20), release(21, 2, 13), next(22, 0, 12);
    /// `[foo:onclick]` is such an error too.
    LocalNamesOfEventProperties: rc(22, 3, 0);
    /// The namespace of a tag name is no part of it, except for `svg` and `math` (4d79a52b2).
    NamespacesOfTagNames: release(19, 2, 23), release(20, 3, 22), release(21, 2, 15), rc(22, 0, 2);
    /// `<geolocation>` (11834a427).
    GeolocationElement: release(21, 1, 4), next(21, 2, 3);
    /// `[aria-label]` and the like can be bound without `attr.` (4138aca91).
    AriaPropertyBindings: next(20, 2, 2);
    /// `ariaInvalid` (803dc8e44).
    AriaInvalidProperty: release(20, 3, 1), next(21, 0, 4);
    /// `ariaLabelledByElements` and the like, and `ariaColIndexText` and `ariaRowIndexText`.
    AriaElementProperties: rc(21, 0, 2);
    /// `credentialless` of `<iframe>` (0152e3cbd).
    CredentiallessIframes: release(22, 0, 2), next(22, 1, 1);
    /// `popover`, `popoverTargetElement` and `popoverTargetAction` (9a2c9f1b2).
    PopoverProperties: release(22, 2, 3), next(22, 3, 2);
    /// Messages about properties name the tag without its namespace (e4f67442b).
    LocalNamesOfTags: rc(22, 3, 0);

    // Components and directives in templates.

    /// NG8023 (ca67828ee).
    MultipleMatchingComponents: next(22, 0, 5);
    /// NG8024 (57432f1b6).
    ConflictingHostDirectiveBindings: next(22, 0, 7);
    /// There is `strictUnclaimedEventNames`.
    UnclaimedEventNames: rc(22, 2, 0);
    /// There is `strictUnknownElements`.
    UnknownElementTypes: next(22, 3, 0);
    /// An `<ng-template>` in `<svg>` or `<math>` has the directives that its attributes match
    /// (a9d6b2fff).
    NgTemplatesInNamespaces: release(22, 2, 2), next(22, 3, 1);
    /// `foreignImports` (88b0e420c).
    ForeignComponents: next(22, 1, 0);
    /// There is `strictNgTemplateTypes` (e4f67442b).
    NgTemplateTypes: rc(22, 3, 0);

    // Components.

    /// A component without the file of its template is a component with an empty one, and has its
    /// other errors too (a1cacc5b1).
    ComponentsWithoutTemplate: next(20, 0, 2);
    /// An error in a template always has a list of related information. An empty line follows it.
    ListsOfRelatedInformation: next(20, 2, 1);
    /// `compileNonExportedClasses: false` leaves out classes that are not standalone, and only after
    /// their decorators were read.
    StandaloneClassesAreExported: next(22, 1, 0);

    // Declaration files.

    /// The lists of the type of an NgModule can be `typeof LIST` (06b004ec5).
    NamedListsOfModules: rc(22, 0, 2);
    /// `declare const Base: typeof A; class B extends Base` has the metadata of `A` (a614bd23c).
    BaseClassesInVariables: next(22, 3, 0);

    /// Without `strictContextGenerics`, the type parameters of directives are written as their
    /// class has them. The names in them can mean nothing in the block (ab061a761).
    CopiesTypeParameters: release(21, 2, 8), next(22, 0, 7);

    // Blocks of host bindings and events.

    /// `[animate.enter]` and `(animate.enter)` in `host` are no property and no event.
    AnimationsInHostBindings: next(20, 2, 2);
    /// `@HostListener` and `host` can listen to the outputs of the class itself (fb1fc823c).
    HostListenersOfOwnOutputs: release(20, 1, 5), next(20, 2, 4);
    /// The target of an event of a void element is that element (527bd778a).
    TargetsOfVoidElements: release(20, 1, 1), next(20, 2, 1);
    /// The check for signals that are not called skips `a!.name`, and what else has something other
    /// than a property before the name (13c8df67d).
    NamesOfOtherReceivers: release(21, 2, 8), next(22, 0, 7);
    /// The directives of the symbol of a template are those that its block has a variable for, not
    /// their host directives too (13c8df67d).
    DirectivesOfSymbols: release(21, 2, 8), next(22, 0, 7);
    /// The check for control flow directives that are not imported only looks at the directives of
    /// the template, not at those of the element that has the `*` (b9f7c1fe8).
    DirectivesOfTemplates: release(22, 2, 2), next(22, 3, 1);
    /// The block of a class is in its source file if its template has a directive that the file does
    /// not export. Before, that is an error (0a7701836).
    InlinesForUnexportedDirectives: release(22, 2, 3), next(22, 3, 2);
    /// The error for a class that a check file cannot import does not say where the class is, and
    /// calls it a symbol also if the file needs a member of the class (8217ef9b2).
    NoPlacesOfUnexportedClasses: release(21, 2, 3), next(22, 0, 2);
    /// The block of a class that has to be in its source file starts in a line of its own
    /// (4f9c824dd). Without that ngtsc does not find the comment with the identifier of the block if
    /// something follows the class in its line, and does not report what is in the block.
    LinesOfInlineBlocks: next(22, 1, 0);
    /// And it is right after the class. Before, it is one character further, where a class in a block
    /// can be out of reach. If the file ends with the class, it is at the start of the file: then its
    /// errors come first, and `@ts-nocheck` is not the first comment any more (f6486074e).
    InlineBlocksRightAfterClasses: release(22, 2, 4), next(22, 3, 3);
    /// The errors of `@HostBinding('name') member` are at the name, not at the member (7fa274510).
    NamesOfHostBindingDecorators: next(22, 0, 8);
    /// `@Component.animations` cannot be used with `animate.enter` and `animate.leave`
    /// (e039c6be0).
    RejectsMixedAnimations: next(21, 0, 9);
    /// The events of `@HostListener('animate.enter')` are those of animations (e5f96c2d8).
    AnimationsOfHostListeners: next(22, 0, 8);
    /// Templates and host bindings can read private members (48a0fd6e8).
    PrivateMembersInTemplates: next(22, 2, 3);

    // Blocks of templates.

    /// The error of a wrong parameter of `@for` does not call it a "paramater".
    SpellingOfLoopParameters: release(19, 0, 6);
    /// A pipe in the `track` expression of a loop is an error of the template, and not only of its
    /// instructions (62cda789a).
    RejectsPipesInTrack: release(20, 3, 5), next(21, 0, 8);
    /// The bindings of an element are not those of the directive in its `*` attribute, but only
    /// what that says itself (89cf62f90).
    OnlyMicrosyntaxInputs: release(20, 3, 1), next(21, 0, 4);
    /// Errors in the call of `ngTemplateContextGuard` are left out (812463c56).
    IgnoresTemplateContextGuards: next(20, 2, 6);
    /// The `;` belongs to a `@let` declaration (6bd172166).
    WholeLetDeclarations: release(21, 2, 11), next(22, 0, 10);
    /// Warnings in external templates say that a warning occurs there, and no error.
    CategoriesOfExternalTemplates: release(20, 0, 7), release(20, 1, 0);
    /// The value that is written to a variable is checked for more of them (6ea13efc2).
    WritesInWrittenValues: next(22, 3, 0);
    /// NG8011 does not count `@let` declarations (439d495aa).
    LetsInContentProjection: release(22, 2, 2), next(22, 3, 1);
    /// NG8011 is also about `@boundary` (d9bd68258).
    BoundariesInContentProjection: release(22, 2, 3), next(22, 3, 2);
    /// `@defer (when a)` is about functions that are not called, as an `if` is (f90e5565e).
    ConditionsOfDeferTriggers: release(21, 1, 6), release(21, 2, 0);
    /// `@for (a of b && c; …)` is about `(b && c)!`, and not about `b && c!`. The operand has a
    /// span, so all errors about it are reported (0ee0a16c4).
    WrappedLoopExpressions: next(22, 3, 0);

    // Expressions in type-check blocks.

    /// An assignment is a binary expression, whose left side has a span of its own (08ee69399).
    AssignmentsAsBinary: next(20, 1, 0);
    /// The span of an object literal is in its parentheses, which it always has. An error at all of
    /// it is one of what is around it (2c87f21ab).
    ParenthesizedLiteralMaps: release(21, 2, 2);
    /// A block is put together as text. Before, TypeScript printed it and put an operand in
    /// parentheses if it needs them, and only then (3828ef191).
    OperandsAsText: release(21, 2, 2);
    /// The keys of object literals have spans (473dd3e1c).
    LiteralMapKeySpans: next(21, 2, 0);
    /// `a?.b` is written as `a?.b`, not as `0 as any ? a!.b : undefined` (47fcbc470).
    NativeSafeNavigation: next(22, 0, 8);
    /// The same for `a?.()` (997b772f2).
    NativeSafeCalls: release(22, 0, 6), next(22, 1, 5);
    /// What follows `a?.b` is a part of its chain, but not of what a check finds for it
    /// (d7b03f552, e8aa222e7).
    SafeNavigationChains: release(22, 1, 2), next(22, 2, 2);
    /// The same for what is not right after it (e9ba39d67).
    DeepSafeNavigationChains: release(22, 1, 4), next(22, 2, 4);
    /// The parameters of arrow functions have spans (9731822b2).
    ArrowFunctionParameterSpans: release(22, 2, 6), rc(22, 3, 0);
}

/// The changes that a version of Angular has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Changes(u128);

impl Changes {
    /// The span of a `@let` declaration, as the version has it.
    pub fn let_declaration_span(self, declaration: &R3LetDeclaration<'_>) -> Span {
        let Span { start, end, .. } = declaration.source_span;
        Span::new(start, if self.has(Change::WholeLetDeclarations) { end } else { end - 1 })
    }

    /// Those of the newest version.
    pub const NEWEST: Self = Self(u128::MAX);

    /// The changes of a version, or of the newest one.
    pub fn of(version: Option<AngularVersion>) -> Self {
        let Some(version) = version else { return Self::default() };
        let has = |change: &&Change| version.fixed_since(change.since());
        Self(Change::ALL.iter().filter(has).fold(0, |set, change| set | change.bit()))
    }

    /// Whether the version has a change.
    pub const fn has(self, change: Change) -> bool {
        self.0 & change.bit() != 0
    }

    /// The same changes, with or without one of them.
    #[must_use]
    pub const fn toggle(self, change: Change) -> Self {
        Self(self.0 ^ change.bit())
    }
}

impl Default for Changes {
    /// Those of the newest version.
    fn default() -> Self {
        Self::NEWEST
    }
}

impl Change {
    const fn bit(self) -> u128 {
        const { assert!(Self::ALL.len() <= u128::BITS as usize) };
        1 << self as u32
    }
}
