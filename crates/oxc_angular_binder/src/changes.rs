//! What releases of Angular changed about the diagnostics of ngtsc.
//!
//! These crates port the newest version. A [`Change`] is something that a version before does in
//! another way; each says since when it is as it is now.

use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::component::Prerelease;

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
    /// There is `typeCheckHostBindings` (1971e57a4).
    HostBindingTypeCheck: next(20, 0, 3);
    /// `typeCheckHostBindings` is on by default (0571b335b).
    HostBindingTypeCheckByDefault: next(21, 0, 3);

    // Links and texts.

    /// Links in messages lead to the documentation of a version (4d535cfaa).
    VersionedDocumentation: release(20, 3, 1), next(21, 0, 4);
    /// Links lead to `next.angular.dev` in every published version, as `DOC_PAGE_BASE_URL` takes a
    /// published version for the one in development (0aaadafc5).
    NextDocumentation: release(21, 0, 9), release(21, 1, 0);
    /// Most errors with a guide link to it (45ebb127e).
    GuideLinks: release(22, 1, 3), next(22, 2, 3);
    /// NG8022 has a guide (36f3bfab9).
    FormFieldGuide: rc(22, 3, 0);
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
    /// NG8117 (5abfe4a89).
    UninvokedFunctionInTextInterpolation: next(20, 2, 2);
    /// NG8021 (563dbd998).
    DeferTriggerMisconfiguration: next(21, 0, 8);
    /// NG8111 also reports arrow functions (2ea6dfc6c).
    ArrowFunctionInEventBinding: release(21, 1, 4), next(21, 2, 3);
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
    /// NG8021 is also about `prefetch` triggers alone (7f9450219).
    PrefetchWithoutMainTrigger: next(22, 0, 7);
    /// NG8021 compares the timeouts of `idle` (b19fda0b1).
    IdlePrefetchTriggers: next(22, 0, 7);
    /// NG8021 compares the options of `viewport`, and triggers without a reference (8edcf4176).
    PrefetchTriggerOptions: next(22, 0, 4);
    /// NG8021 compares the expressions of `when` (6a654fc6b).
    PrefetchWhenExpressions: release(22, 3, 2);

    // Expressions in type-check blocks.

    /// An assignment is a binary expression, whose left side has a span of its own (08ee69399).
    AssignmentsAsBinary: next(20, 1, 0);
    /// The keys of object literals have spans (473dd3e1c).
    LiteralMapKeySpans: next(21, 2, 0);
    /// `a?.b` is written as `a?.b`, not as `0 as any ? a!.b : undefined` (47fcbc470).
    NativeSafeNavigation: next(22, 0, 8);
    /// The same for `a?.()` (997b772f2).
    NativeSafeCalls: release(22, 0, 6), next(22, 1, 5);
    /// What follows `a?.b` is a part of its chain (d7b03f552).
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
        Self(u128::MAX)
    }
}

impl Change {
    const fn bit(self) -> u128 {
        1 << self as u32
    }
}
