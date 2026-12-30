//! Component metadata structures.
//!
//! This module defines the metadata extracted from `@Component` decorators.

use oxc_allocator::Vec;
use oxc_span::Span;
use oxc_str::Ident;

use super::dependency::R3DependencyMetadata;
use crate::directive::{NameInFile, R3InputMetadata};
use crate::hmr::HmrForm;
use crate::output::ast::OutputExpression;
use crate::parser::InterpolationMarkers;

/// Angular prerelease tag (`-next.N` / `-rc.N` in the published version).
///
/// Ordering follows Angular's release cadence: `next.N` builds come off
/// `main` weekly, `rc.N` builds are cut from the release branch later, so
/// `Next` < `Rc` < release. Unrecognized tags map to [`Prerelease::Other`],
/// which sorts below both so an unknown suffix is treated as earlier than
/// any published prerelease of the same `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Prerelease {
    /// Any prerelease tag that is not `next.N` or `rc.N`.
    Other,
    /// A `next.N` (main-branch snapshot) prerelease.
    Next(u32),
    /// An `rc.N` (release candidate) prerelease.
    Rc(u32),
}

impl Prerelease {
    /// Parse a prerelease tag like `next.0` or `rc.1`.
    ///
    /// Unknown tags are kept as [`Prerelease::Other`] rather than dropped so
    /// they still sort below the release of the same triple.
    pub fn parse(tag: &str) -> Self {
        let (channel, ordinal) = tag.split_once('.').unwrap_or((tag, "0"));
        let ordinal: u32 = ordinal.parse().unwrap_or(0);
        match channel {
            "next" => Self::Next(ordinal),
            "rc" => Self::Rc(ordinal),
            _ => Self::Other,
        }
    }
}

/// Angular version information for feature detection.
///
/// Used to determine version-conditional behavior like the default value
/// for `standalone` (false for v18 and earlier, true for v19+).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AngularVersion {
    /// Major version number (e.g., 19 for Angular 19.0.0).
    pub major: u32,
    /// Minor version number (e.g., 0 for Angular 19.0.0).
    pub minor: u32,
    /// Patch version number (e.g., 0 for Angular 19.0.0).
    pub patch: u32,
    /// Prerelease tag (e.g., `Next(0)` for `22.3.0-next.0`), if any.
    pub prerelease: Option<Prerelease>,
}

/// See [`AngularVersion::legacy_control_instructions`].
#[derive(Debug, Clone, Copy)]
pub struct LegacyControls {
    /// The properties that are bound with `ɵɵcontrol`.
    pub names: &'static [&'static str],
    /// Whether the name of the property is the second argument of `ɵɵcontrol`.
    pub passes_name: bool,
    /// Whether `ɵɵcontrolCreate()` follows the end of the element, not its start.
    pub create_after_end: bool,
    /// Whether `ɵɵcontrol` comes after the other bindings of its element. If not, it stays where
    /// the template has it, and the bindings before and after it are ordered separately.
    pub ordered: bool,
}

impl AngularVersion {
    /// Create a new AngularVersion for a stable release.
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch, prerelease: None }
    }

    /// Set the prerelease tag (e.g., `Prerelease::Next(0)` for `-next.0`).
    #[must_use]
    pub fn with_prerelease(mut self, prerelease: Prerelease) -> Self {
        self.prerelease = Some(prerelease);
        self
    }

    /// Check if this version supports implicit standalone default (v19.0.0+).
    ///
    /// Angular v19 and later default `standalone` to `true` when not explicitly set.
    /// Earlier versions default to `false`.
    pub fn supports_implicit_standalone(&self) -> bool {
        self.major >= 19
    }

    /// Check if this version supports `ɵɵconditionalCreate`/`ɵɵconditionalBranchCreate`
    /// (v20.0.0-next.4+).
    ///
    /// Angular v20 introduced `ɵɵconditionalCreate` and `ɵɵconditionalBranchCreate`
    /// instructions for `@if`/`@switch` blocks. Earlier versions use `ɵɵtemplate` instead.
    pub fn supports_conditional_create(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(4))).is_ge()
    }

    /// Check if this version supports standalone `ɵɵinterpolate*` instructions (v20.0.0-rc.2+).
    ///
    /// Angular v20 introduced standalone `ɵɵinterpolate1`–`ɵɵinterpolateV` instructions
    /// used as nested calls within `ɵɵproperty`/`ɵɵattribute`. Earlier versions use
    /// combined `ɵɵpropertyInterpolate*`/`ɵɵattributeInterpolate*` instructions.
    /// `@angular/compiler@20.0.0-rc.2` itself does so for attributes only, and rc.3 for all.
    pub fn supports_value_interpolation(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Rc(2))).is_ge()
    }

    /// Check if an interpolation call drops a trailing `""` argument when no
    /// other argument follows it (v20.0.0-next.2+).
    ///
    /// Before, `ɵɵtextInterpolate1("a", ctx.y, "")` and the v19
    /// `ɵɵpropertyInterpolate*` family kept it (verified against the published
    /// `@angular/compiler@20.0.0-next.1` and `@20.0.0-next.2`).
    pub fn drops_trailing_empty_interpolation_string(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if a template property binding can be `ɵɵariaProperty`
    /// (v20.2.0-next.2+).
    ///
    /// Before, every property binding is `ɵɵproperty` (or `ɵɵdomProperty`),
    /// ARIA names too (verified against the published
    /// `@angular/compiler@20.2.0-next.1` and `@20.2.0-next.2`).
    pub fn supports_aria_property(&self) -> bool {
        self.cmp_release(&Self::new(20, 2, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if this version supports `ɵɵdomProperty` (v20.0.0-next.5+).
    ///
    /// Angular v20 introduced `ɵɵdomProperty` for host/DomOnly property bindings.
    /// Earlier versions use `ɵɵhostProperty` instead.
    pub fn supports_dom_property(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(5))).is_ge()
    }

    /// Check if this version supports `ɵɵanimateEnter`/`ɵɵanimateLeave` (v20.2.0+).
    ///
    /// Angular v20.2 added the `animate.enter` / `animate.leave` bindings. Before
    /// that, a host `[animate.*]` binding is a plain DOM property.
    pub fn supports_animate_instructions(&self) -> bool {
        self.major > 20 || (self.major == 20 && self.minor >= 2)
    }

    /// Check if a two-way binding rejects a `?.` anywhere on its target
    /// (v20.1.4+ / v20.2.0-next.3+).
    ///
    /// `angular/angular#62852` added `hasRecursiveSafeReceiver` to
    /// `_isAllowedAssignmentEvent`, so `[(x)]="a?.b.c"` is an error. Before, only
    /// a target that is itself a safe read (`a?.b`) was. First in 20.1.4 and
    /// 20.2.0-next.3; the 20.0.x and 19.2.x lines never got it.
    pub fn rejects_safe_reads_in_two_way_bindings(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 1, 4),
            Self::new(20, 2, 0).with_prerelease(Prerelease::Next(3)),
        ])
    }

    /// Check if a two-way binding accepts `$any(a)` as its target (v19.1.0-rc.0+).
    ///
    /// Before, `_isAllowedAssignmentEvent` had no `$any(...)` case, so the call
    /// was an error. The 19.0.x line never got it.
    pub fn allows_any_in_two_way_bindings(&self) -> bool {
        self.cmp_release(&Self::new(19, 1, 0).with_prerelease(Prerelease::Rc(0))).is_ge()
    }

    /// Check if the expression parser keeps `(a)` as its own node (v20.0.0-next.2+).
    ///
    /// Before, `parsePrimary` returned the inner expression, so a two-way
    /// target `(a)` was the read `a` and allowed.
    pub fn keeps_parenthesized_expressions(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if `a ?? b` is emitted as it is (v20.0.0-next.1+).
    ///
    /// Before, the `generateNullishCoalesceExpressions` phase expanded it to
    /// `(tmp = a) !== null && tmp !== undefined ? tmp : b` (verified against the
    /// published `@angular/compiler@20.0.0-next.0` and `@20.0.0-next.1`).
    pub fn emits_native_nullish_coalescing(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(1))).is_ge()
    }

    /// Check if `ɵɵlistener` takes the global event target right after the
    /// handler (v20.0.0-next.3+).
    ///
    /// Before, its signature was `ɵɵlistener(name, fn, useCapture, targetResolver)`
    /// and the compiler passed `false` before the resolver (verified against the
    /// published `@angular/compiler@20.0.0-next.2` and `@20.0.0-next.3`).
    pub fn listener_drops_use_capture(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(3))).is_ge()
    }

    /// Check if a `@let` that only its own view reads loses its `ɵɵdeclareLet`,
    /// and with it its slot (v20.0.0-rc.1+).
    ///
    /// Before, only its `ɵɵstoreLet` was removed (verified against the published
    /// `@angular/compiler@20.0.0-rc.0` and `@20.0.0-rc.1`).
    pub fn removes_unused_declare_let(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Rc(1))).is_ge()
    }

    /// Check if the `ɵɵi18nExp()` of a view are made after its `@let` declarations are optimized
    /// (v20.0.0-rc.1+).
    ///
    /// Before, they were made first (`convertI18nText` to `applyI18nExpressions` ran before
    /// `createVariadicPipes`), so a `@let` that needs no slot comes after the i18n block before it,
    /// and they count for the names of temporary variables (verified against ngtsc 19.0.0, 19.2.17
    /// and 20.0.7).
    pub fn makes_i18n_expressions_last(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Rc(1))).is_ge()
    }

    /// Check if the target of `name = value` is resolved like a read of the name
    /// (v20.1.0-next.0+).
    ///
    /// Before, it was always a property of the component, even when a template
    /// variable has the name (verified against the published
    /// `@angular/compiler@20.0.7` and `@20.1.0-next.0`).
    pub fn resolves_assigned_names(&self) -> bool {
        self.cmp_release(&Self::new(20, 1, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if the variables of an `[animate.enter]` or `[animate.leave]` are counted once
    /// (v21.2.0-next.0+).
    ///
    /// Before, `countVariables` visited each expression of the handler twice, with the
    /// instruction and as one of `unit.ops()`, and the second visit decided its offset (verified
    /// against ngtsc 20.3.0, 20.3.7, 21.0.0 and 21.2.10).
    pub fn counts_animation_variables_once(&self) -> bool {
        self.cmp_release(&Self::new(21, 2, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if a listener that doesn't need its view loses its
    /// `ɵɵrestoreView()`/`ɵɵresetView()` pair (v21.2.0-next.0+).
    ///
    /// `optimizeSaveRestoreView` is not in the published
    /// `@angular/compiler@21.1.6`.
    pub fn removes_unused_restore_view(&self) -> bool {
        self.cmp_release(&Self::new(21, 2, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if an illegal forward read of a `@let` or read of an outer variable in a
    /// `track` expression becomes `ɵɵinvalid()` (v22.3.0-next.4+).
    ///
    /// Before, a forward `@let` read became `undefined`, and the `track` one stayed.
    pub fn supports_invalid_instruction(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Next(4))).is_ge()
    }

    /// Check if the expression serializer prints `- -a` with its space, not as `--a`
    /// (v22.3.0-next.0+, which has the `--` operator).
    pub fn separates_unary_operators(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if `animate.leave` needs `ɵɵAnimationsFeature()` (v20.2.0 to v20.3.0).
    ///
    /// In those versions only that feature sets up the registry `ɵɵanimateLeave`
    /// writes to, so the compiler adds it (`addFeatures`). v20.3.1 dropped both.
    pub fn needs_animations_feature(&self) -> bool {
        self.major == 20 && (self.minor == 2 || (self.minor == 3 && self.patch == 0))
    }

    /// Check if `@Pipe()` and `@Pipe(null!)` compile, to a pipe named after its
    /// class (v20.1.0-next.0+). Before, compiler-cli reports "@Pipe must have
    /// exactly one argument" and `@angular/compiler` has no fallback name.
    pub fn supports_pipe_without_metadata(&self) -> bool {
        self.cmp_release(&Self::new(20, 1, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if `@Component.interpolation` and the `interpolation` of a partial
    /// declaration set the markers of the template's interpolations (before
    /// v21.0.0-next.6).
    pub fn reads_interpolation_markers(&self) -> bool {
        self.cmp_release(&Self::new(21, 0, 0).with_prerelease(Prerelease::Next(6))).is_lt()
    }

    /// Check if a component without a template is told which fields it can have
    /// (v21.0.7+ / v21.1.0-rc.0+). Before, ngtsc says "component is missing a
    /// template".
    pub fn names_template_fields(&self) -> bool {
        self.fixed_since(&[
            Self::new(21, 0, 7),
            Self::new(21, 1, 0).with_prerelease(Prerelease::Rc(0)),
        ])
    }

    /// Check if two members of a class can't be inputs, or outputs, of the same
    /// name (`DUPLICATE_BINDING_NAME` in compiler-cli; v22.0.0-next.0+).
    pub fn rejects_duplicate_bindings(&self) -> bool {
        self.cmp_release(&Self::new(22, 0, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if `ɵsetClassMetadata` lists signal members (`input()`,
    /// `viewChild()`, ...) as if they had decorators
    /// (`UndecoratedMetadataExtractor` in compiler-cli): since 20.3.5 and
    /// 21.0.0-next.8. Before, it lists decorated members only.
    pub fn lists_signal_members_in_class_metadata(&self) -> bool {
        if self.major == 20 {
            return self.cmp_release(&Self::new(20, 3, 5)).is_ge();
        }
        self.cmp_release(&Self::new(21, 0, 0).with_prerelease(Prerelease::Next(8))).is_ge()
    }

    /// Check if `ɵsetClassMetadata` inlines the template and styles of a
    /// component whose decorator is imported under another name (`Component as
    /// Cmp`): since 22.3.4 and 22.4.0-next.2. Before,
    /// `transformDecoratorResources` compares the name as written.
    pub fn inlines_resources_of_an_aliased_component(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 3, 4),
            Self::new(22, 4, 0).with_prerelease(Prerelease::Next(2)),
        ])
    }

    /// Check if the `.d.ts` types `ɵprov` as `ɵɵInjectableDeclaration<any>`
    /// (`createInjectableType`): since 22.1.6 and 22.2.0-next.6. Before,
    /// 22.1.5 and 22.2.0-next.5 included, it writes the class (published
    /// `@angular/compiler` packages).
    pub fn types_injectables_as_any(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 6),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(6)),
        ])
    }

    /// Check if `input(1) as any` and `(input(1))` are read like `input(1)`
    /// (`tryParseInitializerApi` in compiler-cli): since 20.0.5 and
    /// 20.1.0-next.3. Before, the member is no input, output or query.
    pub fn unwraps_initializer_apis(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 0, 5),
            Self::new(20, 1, 0).with_prerelease(Prerelease::Next(3)),
        ])
    }

    /// Check if `extends A` is a use of an import that `deferredImports` names,
    /// so the import stays (`DeferredSymbolTracker` in compiler-cli): since
    /// 22.1.2 and 22.2.0-next.2.
    pub fn tracks_extends_of_deferred_imports(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 2),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(2)),
        ])
    }

    /// Check if a constructor parameter's type is written through the file's own
    /// import (`ɵɵinject(Svc)`), not a generated one (`ɵɵinject(i1.Svc)`): since
    /// 22.3.2 (`reusableImport` in compiler-cli's `typeToValue`; there is no
    /// 22.3.1).
    pub fn reuses_constructor_type_imports(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 2)).is_ge()
    }

    /// Check if a member of a namespace import (`import * as ns`) can be
    /// referred to as `ns.x`, like an input's `transform: ns.toNumber`: since
    /// 22.3.2 (`Reference.getExpressionIn` in compiler-cli). Before, only an
    /// identifier could, so ngtsc rejected that transform.
    ///
    /// The same version began to write the classes of `hostDirectives` as the
    /// file does (`Dir`, `ns.Dir`), not through a generated import (`i1.Dir`;
    /// `createHostDirectivesFeatureArg` in compiler).
    pub fn names_namespace_members(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 2)).is_ge()
    }

    /// Check if the compiler knows selectorless components, behind the internal
    /// option `_enableSelectorless` (v20.0.0-next.9+, removed in v22.3.0-rc.0).
    pub fn supports_selectorless(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(9))).is_ge()
            && self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_lt()
    }

    /// The form of the HMR code of this version (see [`HmrForm`]), read in the published
    /// `@angular/compiler`, `@angular/core` and `@angular/build`.
    pub(crate) fn hmr_form(&self) -> Option<HmrForm> {
        let next = |minor, n| Self::new(19, minor, 0).with_prerelease(Prerelease::Next(n));
        let rc_20 = Self::new(20, 0, 0).with_prerelease(Prerelease::Rc(2));
        Some(if self.fixed_since(&[Self::new(19, 2, 12), rc_20]) {
            HmrForm::UrlFunction
        } else if self.fixed_since(&[Self::new(19, 1, 6), next(2, 3)]) {
            HmrForm::Invalidate
        } else if self.cmp_release(&Self::new(19, 1, 2)).is_ge() {
            HmrForm::RelativeUrl
        } else if self.cmp_release(&Self::new(19, 1, 0)).is_ge() {
            HmrForm::ResolvedUrl
        } else if self.fixed_since(&[Self::new(19, 0, 2), next(1, 1)]) {
            HmrForm::Modules
        } else if self.cmp_release(&Self::new(19, 0, 1)).is_ge() {
            HmrForm::Core
        } else {
            return None;
        })
    }

    /// Check if a generated namespace alias can have the name of a property, a
    /// label or an export of the file (`i0` in a file with a class field `i0`):
    /// since 22.3.2 (`getBindingNames` in compiler-cli). Before, any identifier
    /// of the file made it `i0_1`.
    pub fn aliases_ignore_property_names(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 2)).is_ge()
    }

    /// Check if an enum member without an initializer has its index for a
    /// value in decorator metadata, not `undefined` (v19.1.5+ / v19.2.0-next.2+).
    pub fn numbers_enum_members(&self) -> bool {
        self.fixed_since(&[
            Self::new(19, 1, 5),
            Self::new(19, 2, 0).with_prerelease(Prerelease::Next(2)),
        ])
    }

    /// Check if the type of a `declare const X: typeof ns.Y` is read
    /// (v21.0.7+ and v21.1.0-rc.0+).
    pub fn reads_qualified_type_queries(&self) -> bool {
        self.fixed_since(&[
            Self::new(21, 0, 7),
            Self::new(21, 1, 0).with_prerelease(Prerelease::Rc(0)),
        ])
    }

    /// Check if the type of a `declare const X: K` is read when it names a
    /// class, also in another module (`import('./k').K`): then `X` is a
    /// reference to `K` (v22.0.0-rc.2+).
    pub fn reads_type_references(&self) -> bool {
        self.cmp_release(&Self::new(22, 0, 0).with_prerelease(Prerelease::Rc(2))).is_ge()
    }

    /// Check if the type of a `declare const X: 'a' & Brand` is read
    /// (v22.3.0-next.0+), and one in parentheses.
    pub fn reads_intersection_types(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if `@Component.animations` can't be used with `animate.enter` and
    /// `animate.leave` (v21.0.0-next.9+).
    pub fn rejects_mixed_animations(&self) -> bool {
        self.cmp_release(&Self::new(21, 0, 0).with_prerelease(Prerelease::Next(9))).is_ge()
    }

    /// Check if a field initializer or the constructor can't call a required
    /// input, model or query (v20.3.1+ / v21.0.0-next.4+).
    pub fn rejects_required_initializer_invocations(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 1),
            Self::new(21, 0, 0).with_prerelease(Prerelease::Next(4)),
        ])
    }

    /// Check if this version supports the `@Service` decorator (v22.0.0+).
    ///
    /// Angular v22 introduced the `@Service` decorator as a lighter alternative to
    /// `@Injectable`. The runtime gains `compileService`/`ɵɵdefineService` in the same
    /// release, so earlier versions cannot consume downleveled `@Service` metadata.
    pub fn supports_service_decorator(&self) -> bool {
        self.major >= 22
    }

    /// Whether the default component change-detection strategy is `OnPush`
    /// (v22.0.0+).
    ///
    /// Angular v22 made `OnPush` (0) the default strategy and added `Eager` (1).
    /// The runtime computes `onPush = changeDetection !== Eager`, so the full
    /// definition omits `changeDetection` for `OnPush` and emits `1` for `Eager`.
    /// Before v22 the default was `Default`/`Eager` (1) and the runtime computed
    /// `onPush = changeDetection === OnPush`, so the definition instead omits the
    /// default and emits `0` for an explicit `OnPush`.
    pub fn change_detection_default_is_on_push(&self) -> bool {
        self.major >= 22
    }

    /// Check if this version has `ChangeDetectionStrategy.Eager`
    /// (v21.2.0-next.2+), the value that was only named `Default` before.
    pub fn has_eager_change_detection(&self) -> bool {
        self.cmp_release(&Self::new(21, 2, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if `ChangeDetectionStrategy` or `ViewEncapsulation` of this
    /// version has a member that some version has
    /// (`ExperimentalIsolatedShadowDom` is there since v21.0.0-rc.2).
    pub fn has_enum_member(&self, member: &str) -> bool {
        match member {
            "Eager" => self.has_eager_change_detection(),
            "ExperimentalIsolatedShadowDom" => {
                self.cmp_release(&Self::new(21, 0, 0).with_prerelease(Prerelease::Rc(2))).is_ge()
            }
            _ => true,
        }
    }

    /// Check if ngtsc's `signalMetadataTransform` names the signals that
    /// `function` of `@angular/core` or `@angular/common` creates (checked
    /// against the published compilers; `None` for the transform itself).
    pub fn names_signals_of(&self, function: Option<&str>) -> bool {
        let next =
            |major, minor, n| Self::new(major, minor, 0).with_prerelease(Prerelease::Next(n));
        match function {
            Some("linkedSignal") => self.fixed_since(&[Self::new(20, 3, 3), next(21, 0, 6)]),
            Some("resource" | "httpResource") => self.is_at_least(21, 0, 1),
            Some("afterRenderEffect") => self.fixed_since(&[Self::new(22, 2, 1), next(22, 3, 0)]),
            _ => self.cmp_release(&next(20, 1, 0)).is_ge(),
        }
    }

    /// Check if ngtsc's `signalMetadataTransform` looks the function up by its
    /// source text, to know its package (v21.0.1+, with `httpResource`).
    pub fn names_signals_by_source_text(&self) -> bool {
        self.is_at_least(21, 0, 1)
    }

    /// Check if ngtsc's `signalMetadataTransform` gives the options of a signal
    /// the `debugName` as a property for dev mode only (v21.0.1+). Before, it
    /// wrote them twice: `...(ngDevMode ? [{ debugName: "x", …o }] : [{ …o }])`.
    pub fn spreads_debug_name(&self) -> bool {
        self.is_at_least(21, 0, 1)
    }

    /// Check if ngtsc's `signalMetadataTransform` adds no argument in
    /// production to a signal without options: `...(ngDevMode ? [{ … }] : [])`.
    /// v21.0.1, v21.0.2 and v21.1.0-next.0 gave it an empty object.
    pub fn adds_no_empty_signal_options(&self) -> bool {
        !self.spreads_debug_name()
            || self.fixed_since(&[
                Self::new(21, 0, 3),
                Self::new(21, 1, 0).with_prerelease(Prerelease::Next(1)),
            ])
    }

    /// Check if ngtsc's `signalMetadataTransform` also names a required query
    /// (`viewChild.required('x')`; v22.0.6+ / v22.1.0-next.5+). Before, it
    /// took the locator for the options of the call and left it alone.
    pub fn names_required_queries(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 0, 6),
            Self::new(22, 1, 0).with_prerelease(Prerelease::Next(5)),
        ])
    }

    /// Check if this version has the `specializeControlProperties` phase
    /// (v21.2.0-next.2+): `ɵɵcontrol()` follows the `ɵɵproperty()` of the
    /// `formField` control directive and takes no arguments. See
    /// [`Self::legacy_control_instructions`] for the versions before.
    pub fn supports_control_instructions(&self) -> bool {
        self.cmp_release(&Self::new(21, 2, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// How this version writes control instructions if it has them, but not the
    /// `specializeControlProperties` phase (v21.0.0-next.7 to v21.2.0-next.1):
    /// `ɵɵcontrol(value)` stands in for the `ɵɵproperty()`. Each change was
    /// checked against the published `@angular/compiler` before and after it.
    pub fn legacy_control_instructions(&self) -> Option<LegacyControls> {
        let version =
            |minor, patch, prerelease| Self::new(21, minor, patch).with_prerelease(prerelease);
        let first = version(0, 0, Prerelease::Next(7));
        if self.cmp_release(&first).is_lt() || self.supports_control_instructions() {
            return None;
        }
        // `formField` came with the second argument of `ɵɵcontrol`.
        let has_form_field =
            self.fixed_since(&[Self::new(21, 0, 7), version(1, 0, Prerelease::Rc(0))]);
        let ordered = self.fixed_since(&[Self::new(21, 0, 9), Self::new(21, 1, 0)]);
        let names: &[&str] = if self.cmp_release(&first).is_eq() {
            &["control"]
        } else if !has_form_field {
            &["field"]
        } else if !ordered {
            &["field", "formField"]
        } else {
            &["formField"]
        };
        Some(LegacyControls {
            names,
            passes_name: has_form_field,
            create_after_end: self
                .fixed_since(&[Self::new(21, 0, 3), version(1, 0, Prerelease::Next(1))]),
            ordered,
        })
    }

    /// Check if this version emits control instructions for the extended set of
    /// control properties (v22.0.0+).
    ///
    /// Angular v22 broadened `specializeControlProperties` beyond `formField`:
    /// `formControl`, `formControlName`, and `ngModel` (including two-way
    /// `[(ngModel)]`) now also emit the paired `ɵɵcontrolCreate()` /
    /// `ɵɵcontrol()` instructions. Earlier versions only do this for `formField`,
    /// so emitting the extra instructions against a < v22 runtime would diverge.
    pub fn supports_extended_control_properties(&self) -> bool {
        self.major >= 22
    }

    /// Check if this version anchors `ɵɵcontrolCreate()` at the element's first
    /// create instruction (v22.1.8+ and v22.2.0+).
    ///
    /// Through v22.1.7, `findCreateInstruction` kept the *last* matching create
    /// op, so `ɵɵcontrolCreate()` landed after `ElementEnd`/`ContainerEnd` (and
    /// `Template` was a valid anchor). v22.2.0 switched to the *first* matching
    /// op and narrowed the anchor kinds to `Element`, `ElementStart`,
    /// `Container`, and `ContainerStart`, so the instruction sits right after
    /// the element start (before listeners) and `ng-template` no longer gets
    /// control instructions. The change was backported to v22.1.8 (verified
    /// against the published `@angular/compiler@22.1.7` and `@22.1.8`).
    pub fn uses_first_control_anchor(&self) -> bool {
        self.major > 22
            || (self.major == 22 && (self.minor >= 2 || (self.minor == 1 && self.patch >= 8)))
    }

    /// Check if this version uses modern optional-chaining semantics (v22.0.0+).
    ///
    /// Angular v22 changed the safe-navigation operator (`?.`) in template
    /// expressions to yield `undefined` (native optional chaining) instead of the
    /// legacy `null`. Earlier versions default to the legacy `== null ? null`
    /// expansion. Users can opt back into legacy behavior with the
    /// `legacyOptionalChaining` compiler option, or per-expression by wrapping it
    /// in the `$safeNavigationMigration(...)` magic function.
    ///
    /// See `angular/angular@2896c93cc1`.
    pub fn supports_modern_optional_chaining(&self) -> bool {
        self.major >= 22
    }

    /// Check if this version's linker links `?.` natively in declarations of
    /// v22 or later (v22.0.0-next.10+), with its `legacyOptionalChaining`
    /// option. Earlier linkers always link it the legacy way.
    pub fn links_native_optional_chaining(&self) -> bool {
        if self.major == 22 && self.minor == 0 && self.patch == 0 {
            return match self.prerelease {
                None => true,
                Some(prerelease) => prerelease >= Prerelease::Next(10),
            };
        }
        self.major >= 22
    }

    /// Whether this version is `22.2.0-next.<next>` or later.
    fn is_at_least_22_2_next(&self, next: u32) -> bool {
        match (self.major, self.minor, self.patch) {
            (22, 2, 0) => {
                self.prerelease.is_none_or(|prerelease| prerelease >= Prerelease::Next(next))
            }
            triple => triple > (22, 2, 0),
        }
    }

    /// Check if `@Component.deferredImports` may map block names to their
    /// dependencies, which `@defer (name blockName)` picks (v22.2.0-next.4+,
    /// `angular/angular@b06ff75370`). Before, `name` is an unknown trigger.
    pub fn supports_named_deferred_imports(&self) -> bool {
        self.is_at_least_22_2_next(4)
    }

    /// Check if `@Component.deferredImports` must map block names to their
    /// dependencies: an array is an error (v22.2.0-next.5+,
    /// `angular/angular@9f440907e8`). Before, the array is the only form
    /// (or, in v22.2.0-next.4, one of two).
    pub fn requires_named_deferred_imports(&self) -> bool {
        self.is_at_least_22_2_next(5)
    }

    /// Check if a syntax error in a `host` property is reported at its string,
    /// not at all of `host` (v19.0.1+, `angular/angular@4e9244990a`).
    pub fn reports_host_errors_at_strings(&self) -> bool {
        self.cmp_release(&Self::new(19, 0, 1)).is_ge()
    }

    /// Check if the error for a pipe in a `host` property has the position of
    /// the text where the one in the expression belongs, and `undefined` where
    /// the position belongs (before v20.1.0-next.3).
    pub fn misplaces_host_binding_positions(&self) -> bool {
        self.cmp_release(&Self::new(20, 1, 0).with_prerelease(Prerelease::Next(3))).is_lt()
    }

    /// Check if `ShadowCss` looks for `::ng-deep` in each rule's selector with
    /// a fresh regex (v22.2.2+ / v22.3.0-next.1+).
    ///
    /// `angular/angular@a4f1a94948` (v22.2.0-next.2) called `.test()` on the
    /// global `_shadowDeepSelectors` regex, so its `lastIndex` carried over to
    /// the next rule when nothing reset it, and a following `::ng-deep` could
    /// be missed. `angular/angular@ff0dbf1cd4` fixed that in v22.3.0-next.1,
    /// and it was cherry-picked into v22.2.2 (`fa63bfad14`).
    ///
    /// Oxc reproduces the leak only within one stylesheet: in Angular the regex
    /// is shared by the whole process, so `lastIndex` also carries over from
    /// the stylesheet compiled before, which Oxc cannot know. See
    /// `SelectorScoper::deep_selectors_last_index` in `styles/encapsulation.rs`.
    pub fn isolates_ng_deep_detection(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 2, 2),
            Self::new(22, 3, 0).with_prerelease(Prerelease::Next(1)),
        ])
    }

    /// Check if `ShadowCss` also scopes an `animation` or `animation-name`
    /// declaration that follows a `{`, and ends its value at a `}` too
    /// (v22.1.4+ / v22.2.0-next.4+, `angular/angular@58b0cb4735`, "scope
    /// animations declared in minified nested rules").
    pub fn scopes_minified_animation_declarations(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 4),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(4)),
        ])
    }

    /// Check if this version's runtime supports chained query instructions
    /// (`ɵɵviewQuery(p1)(p2)`, `ɵɵcontentQuerySignal(...)(...)`).
    ///
    /// Until `angular/angular@ae1c0dc4` ("perf(compiler): chain query creation
    /// instructions", landed in v21.1.0 and cherry-picked into v21.0.4 as
    /// `f901cc9e`), `ɵɵviewQuery` / `ɵɵcontentQuery` / `ɵɵviewQuerySignal` /
    /// `ɵɵcontentQuerySignal` all returned `void`. Chained emit on those
    /// versions throws at runtime: `TypeError: ɵɵviewQuery(...) is not a
    /// function`. From v21.0.4+ they return `typeof <fn>` and chain safely.
    pub fn supports_chained_queries(&self) -> bool {
        // v22+ unconditionally, v21.1.0+ on the v21 line, v21.0.4+ on the
        // v21.0 cherry-pick. Anything below v21 is `void`-return territory.
        if self.major >= 22 {
            return true;
        }
        if self.major == 21 {
            if self.minor >= 1 {
                return true;
            }
            return self.minor == 0 && self.patch >= 4;
        }
        false
    }

    /// Check if this version has the `ɵɵenableIncrementalHydrationRuntime`
    /// instruction (v22.0.0-next.11+).
    ///
    /// From that release `withIncrementalHydration()` alone no longer turns
    /// incremental hydration on: a compiled template must also call the
    /// instruction, so every view with a `hydrate` trigger emits it. Earlier
    /// runtimes don't export it and turn the feature on from the provider
    /// alone.
    pub fn supports_incremental_hydration_runtime(&self) -> bool {
        if self.major == 22 && self.minor == 0 && self.patch == 0 {
            return match self.prerelease {
                None => true,
                Some(prerelease) => prerelease >= Prerelease::Next(11),
            };
        }
        self.is_at_least(22, 0, 0)
    }

    /// Check if `ɵɵdefer` gets a flag for a block with `hydrate` triggers (v19.0.2+ /
    /// v19.1.0-next.1+).
    pub fn flags_hydrated_defer_blocks(&self) -> bool {
        self.fixed_since(&[
            Self::new(19, 0, 2),
            Self::new(19, 1, 0).with_prerelease(Prerelease::Next(1)),
        ])
    }

    /// Check if the pipes a template uses are listed after its directives, not in the order of
    /// `imports` (v20.1.0-next.0+).
    pub fn lists_pipes_after_directives(&self) -> bool {
        self.cmp_release(&Self::new(20, 1, 0).with_prerelease(Prerelease::Next(0))).is_ge()
    }

    /// Check if this version emits the `attrs` field on `ɵcmp` (before
    /// v22.0.0-next.4).
    ///
    /// Until then `compileComponentFromMetadata` pooled the attributes of the
    /// component's first selector (`[bitBadge]` gives `["bitBadge", ""]`) and set
    /// `attrs` to that constant. No runtime ever read it, and
    /// `angular/angular@d99ab0e040` ("fix(compiler): stop generating unused
    /// field") removed it in v22.0.0-next.4; it was never backported. The
    /// constant still takes a `_cN` index on older versions.
    pub fn emits_selector_attrs(&self) -> bool {
        if self.major == 22 && self.minor == 0 && self.patch == 0 {
            return matches!(self.prerelease, Some(prerelease) if prerelease < Prerelease::Next(4));
        }
        self.major < 22
    }

    /// Check if this version compiles component templates in DOM-only mode
    /// (v20.1.0-next.3+).
    ///
    /// From that release a full build compiles the template of a standalone
    /// component without directive dependencies with `ɵɵdomElementStart`,
    /// `ɵɵdomListener`, `ɵɵdomProperty` and the other DOM-only instructions
    /// (`TemplateCompilationMode.DomOnly`). `20.1.0-next.2` and earlier always
    /// use the full instructions.
    pub fn supports_dom_only_templates(&self) -> bool {
        if self.major == 20 && self.minor == 1 && self.patch == 0 {
            return match self.prerelease {
                None => true,
                Some(prerelease) => prerelease >= Prerelease::Next(3),
            };
        }
        self.is_at_least(20, 1, 0)
    }

    /// Check if this version namespaces CSS custom properties (v22.1.0-next.5+,
    /// `angular/angular#68846`).
    ///
    /// Component styles (`namespaceCssVariables`), template `[style.--x]`
    /// bindings and host `[style.--x]` bindings rename `--x` to `--%NS%x`, and
    /// `--global--x` to `--x`. The renderer of the same release replaces `%NS%`
    /// with `CSS_VAR_NAMESPACE`, so an older runtime would keep it literally.
    pub fn namespaces_css_variables(&self) -> bool {
        self.cmp_release(&Self::new(22, 1, 0).with_prerelease(Prerelease::Next(5))).is_ge()
    }

    /// Check if a `class.a.b` binding binds the whole `a.b` (v22.2.3+ /
    /// v22.3.0-next.2+, checked against the published compilers).
    ///
    /// Before, a template binding took only `a` (`parts[1]`) and a host
    /// binding dropped what follows the last `.` (`class.a.b.c` binds `a.b`).
    /// 22.1.8, 21.2.27, 20.3.36 and 19.2.25 still split it.
    pub fn keeps_dotted_class_names(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 2, 3),
            Self::new(22, 3, 0).with_prerelease(Prerelease::Next(2)),
        ])
    }

    /// Check if a host binding `[style!x]` is a `[style]` binding and `[class!x]` binds the class
    /// `x`, and if any host property name loses a trailing `!important` (before v22.3.2; there is
    /// no v22.3.1). Later versions strip `!important` after `style.` and `class.` only.
    pub fn reads_bang_host_bindings(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 2)).is_lt()
    }

    /// Check if the JIT transform writes `transform: undefined` into the
    /// `Input` decorator of an `input()` field, not of a `model()` one (before
    /// v22.3.0-next.3, checked against the published compilers). The same
    /// change keeps the name of the field, which its `debugName` is made of.
    pub fn jit_signal_inputs_have_transform(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Next(3))).is_lt()
    }

    /// Check if this version namespaces the name of an `@property` rule
    /// (`@property --x` to `@property --%NS%x`; v22.1.6+ / v22.2.0-next.6+,
    /// `angular/angular@9b80d4ce9e`).
    ///
    /// Before, `_cssVariableRe` had no `@property\s+` branch, so only a
    /// `var(--x)` usage or a `--x:` declaration of that name was namespaced.
    pub fn namespaces_property_rule_names(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 6),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(6)),
        ])
    }

    /// Check if this version's `ShadowCss` still runs the legacy Shadow DOM
    /// polyfill passes (before v22.0.0-rc.0).
    ///
    /// Until then `shimCssText` rewrote `polyfill-next-selector`,
    /// `polyfill-rule` and `polyfill-unscoped-rule` blocks and replaced the
    /// `::shadow` / `::content` combinators with a space. v22.0.0-rc.0 dropped
    /// all four passes (`22.0.0-next.12` still has them), so a v22 stylesheet
    /// scopes those tokens like any other selector text.
    pub fn uses_shadow_css_polyfills(&self) -> bool {
        if self.major == 22 && self.minor == 0 && self.patch == 0 {
            return matches!(self.prerelease, Some(prerelease) if prerelease < Prerelease::Rc(0));
        }
        self.major < 22
    }

    /// Check if `ShadowCss` turns `:host(.a, .b)` into a selector for `.a` and one for `.b`
    /// (before v22.0.0-rc.0). Since then it keeps a list as it is (verified against the
    /// published `@angular/compiler@22.0.0-next.12` and `@22.0.0-rc.0`).
    pub fn expands_host_selector_lists(&self) -> bool {
        self.cmp_release(&Self::new(22, 0, 0).with_prerelease(Prerelease::Rc(0))).is_lt()
    }

    /// Check if `ShadowCss` leaves a newline for each CSS comment, besides those in it
    /// (before v21.2.6 / v22.0.0-next.5).
    pub fn ends_css_comments_with_newline(&self) -> bool {
        !self.fixed_since(&[
            Self::new(21, 2, 6),
            Self::new(22, 0, 0).with_prerelease(Prerelease::Next(5)),
        ])
    }

    /// Check if this version is `major.minor.patch` or newer.
    ///
    /// Compares the release triple only: a prerelease of `22.3.0` counts as
    /// `>= 22.2.2` even though it predates the `22.3.0` stable. Callers gating
    /// on a fix that landed mid-`next` cycle must compare the stored
    /// prerelease against the cutoff explicitly (see
    /// [`AngularVersion::at_22_2_2_cutoff_or_later`]).
    pub fn is_at_least(&self, major: u32, minor: u32, patch: u32) -> bool {
        (self.major, self.minor, self.patch) >= (major, minor, patch)
    }

    /// True when the fixes shipped in `22.2.2` / `22.3.0-next.1` apply.
    ///
    /// Every prerelease of `22.3.0` before `next.1` — `next.0`, plus any
    /// unrecognized tag which parses to [`Prerelease::Other`] and sorts below
    /// `next`/`rc` — was cut before the fixes landed on `main`, so it must
    /// compare strictly below the `next.1` cutoff rather than be excluded by
    /// ordinal. [`AngularVersion::Rc`] sorts after `Next`, so `rc` builds
    /// take the fixed path.
    fn at_22_2_2_cutoff_or_later(&self) -> bool {
        if self.major == 22 && self.minor == 3 && self.patch == 0 {
            return match self.prerelease {
                None => true,
                Some(prerelease) => prerelease >= Prerelease::Next(1),
            };
        }
        self.is_at_least(22, 2, 2)
    }

    /// Check if this version drops `img|src` and `video|src` from the URL
    /// security context (v22.2.2+ / v22.3.0-next.1+).
    ///
    /// `angular/angular@439ff1bdf4` ("refactor(compiler): remove img/video src
    /// attribute from the URL security context") landed only on the v22 line,
    /// so a bound `src` on `<img>`/`<video>` no longer receives
    /// `ɵɵsanitizeUrl`. The 19.x/20.x/21.x security backports kept the keys.
    /// `22.3.0-next.0` and every earlier `22.3.0` prerelease are excluded:
    /// they sort after `22.2.2` by triple but were cut before the fix landed
    /// on `main` (first in `v22.3.0-next.1`).
    pub fn drops_img_video_src_url_context(&self) -> bool {
        self.at_22_2_2_cutoff_or_later()
    }

    /// Check if this version strips the `:svg:`/`:math:` namespace prefix from
    /// the single-root tag passed to `ɵɵconditionalCreate` /
    /// `ɵɵconditionalBranchCreate` / `ɵɵrepeaterCreate` (v22.2.2+ /
    /// v22.3.0-next.1+).
    ///
    /// `angular/angular@0244a1cb3` ("fix(compiler): match namespaced root nodes
    /// of control flow blocks against ng-content tag selectors") was never
    /// backported to the 21.x/20.x/19.x lines. `22.3.0-next.0` and every
    /// earlier `22.3.0` prerelease are excluded: they sort after `22.2.2` by
    /// triple but were cut before the fix landed on `main` (first in
    /// `v22.3.0-next.1`).
    pub fn strips_namespaced_block_tag(&self) -> bool {
        self.at_22_2_2_cutoff_or_later()
    }

    /// Check if the element preparser drops `<script>` in every namespace
    /// (`:xml:script`), not only `:svg:script` (v22.2.2+ / v22.3.0-next.1+).
    pub fn strips_script_in_any_namespace(&self) -> bool {
        self.at_22_2_2_cutoff_or_later()
    }

    /// Check if the element preparser drops `:math:script` (v22.1.2+ /
    /// v22.2.0-next.2+; not 21.2.28 or 20.3.36).
    pub fn strips_math_script(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 2),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(2)),
        ])
    }

    /// Check if an attribute binding on `<ng-container>` is an error (v20.3.3+ /
    /// v21.0.0-next.6+; not in the 19.x line).
    pub fn rejects_ng_container_attribute_bindings(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 3),
            Self::new(21, 0, 0).with_prerelease(Prerelease::Next(6)),
        ])
    }

    /// Check if `i18n-on*` is an error, as the attribute may be an event handler (v20.3.27+ /
    /// v21.2.19+ / v22.0.1+ / v22.1.0-next.0+; not in the 19.x line).
    pub fn rejects_i18n_event_attributes(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 27),
            Self::new(21, 2, 19),
            Self::new(22, 0, 1),
            Self::new(22, 1, 0).with_prerelease(Prerelease::Next(0)),
        ])
    }

    /// Check if `on` and `only` count as event handlers for
    /// [`Self::rejects_i18n_event_attributes`], too (v22.0.1 and v22.1.0-next.0, which test the
    /// prefix alone).
    pub fn rejects_i18n_on_and_only(&self) -> bool {
        let first = |minor, patch, prerelease| Self { major: 22, minor, patch, prerelease };
        [first(0, 1, None), first(1, 0, Some(Prerelease::Next(0)))]
            .iter()
            .any(|version| self.cmp_release(version).is_eq())
    }

    /// Check if the attributes of `<ng-content>` are a shared constant (v21.2.16+ /
    /// v22.0.0-rc.3+; angular/angular@2891f7e) and not an array in `ɵɵprojection(...)`.
    pub fn pools_projection_attributes(&self) -> bool {
        self.fixed_since(&[
            Self::new(21, 2, 16),
            Self::new(22, 0, 0).with_prerelease(Prerelease::Rc(3)),
        ])
    }

    /// Check if generated code that may have type errors has a `/* @ts-ignore */` (v22+): a
    /// factory with dependencies, the `import()` of a deferred dependency, `$localize`, ...
    ///
    /// First in 22.0.0-next.4 (`tsIgnoreComment` of the published `@angular/compiler` packages).
    pub fn emits_ts_ignore_comments(&self) -> bool {
        self.fixed_since(&[Self::new(22, 0, 0).with_prerelease(Prerelease::Next(4))])
    }

    /// Check if the messages of a template after the first 250 are in functions of their own
    /// (v22.1.8+ / v22.2.0+), for the limits of TypeScript's control flow analysis.
    ///
    /// The first of the published `@angular/compiler` packages with `MESSAGE_EXTRACTION_LIMIT`.
    pub fn extracts_i18n_messages(&self) -> bool {
        self.fixed_since(&[Self::new(22, 1, 8), Self::new(22, 2, 0)])
    }

    /// Check if the parser drops the leading colon of a tag or attribute name (before
    /// v22.3.0-rc.0): `<b :foo>` has the attribute `foo`. Later versions keep and reject it.
    pub fn drops_leading_colon_of_names(&self) -> bool {
        !self.rejects_namespaced_event_attribute_bindings()
    }

    /// Check if an error in how a component declares its template leaves ngtsc with the component,
    /// which gets an empty one (v20.0.0-next.2+). Before, the error was fatal: ngtsc reported
    /// nothing else about the class.
    ///
    /// `angular/angular@a1cacc5b1` (verified against the published
    /// `@angular/compiler-cli@20.0.0-next.1` and `@20.0.0-next.2`).
    pub fn recovers_from_template_errors(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if an error in the `schemas` of an NgModule leaves ngtsc with the NgModule
    /// (v20.0.0-rc.1+). Before, the error was fatal, and the class was no NgModule for others.
    ///
    /// Verified against the published `@angular/compiler-cli@20.0.0-rc.0` and `@20.0.0-rc.1`.
    pub fn recovers_from_schemas_errors(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Rc(1))).is_ge()
    }

    /// Check if a component imports the pipes of its template after all else (v20.0.0-next.9+).
    /// Before, they came in the order of its scope. It decides which one ngtsc reports if it can
    /// import neither a pipe nor a directive.
    ///
    /// Verified against the published `@angular/compiler-cli@20.0.0-next.8` and `@20.0.0-next.9`.
    pub fn imports_pipes_last(&self) -> bool {
        self.cmp_release(&Self::new(20, 0, 0).with_prerelease(Prerelease::Next(9))).is_ge()
    }

    /// Check if this version keeps the metadata of a class with
    /// `standalone: false` under `strictStandalone`. Before, the error is
    /// fatal, and an NgModule that lists the class has errors too.
    ///
    /// `angular/angular@74b294cd5`, first in 22.1.4 and 22.2.0-next.4.
    pub fn keeps_strict_standalone_metadata(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 4),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(4)),
        ])
    }

    /// Check if this version sanitizes two-way property bindings
    /// (`[(innerHTML)]`, `[(href)]`, ...).
    ///
    /// `angular/angular@3c70270c96` added `TwoWayProperty` to
    /// `resolveSanitizers`. First released in 20.3.25, 21.2.17, 22.0.1 and
    /// 22.1.0-next.0; the 19.2.x line never got it.
    pub fn sanitizes_two_way_properties(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 25),
            Self::new(21, 2, 17),
            Self::new(22, 0, 1),
            Self::new(22, 1, 0).with_prerelease(Prerelease::Next(0)),
        ])
    }

    /// Check if this version treats `href` / `xlink:href` of every MathML
    /// element as a URL sink (`:math:*`), not only a fixed element list.
    ///
    /// `angular/angular@3927a5b271`, first in 22.0.1 and 22.1.0-next.0. The
    /// 20.3.28 / 21.2.20 backports of the concrete-host fix
    /// (`angular/angular@2f96c8020f`, `angular/angular@6afe6fa781`) carry it
    /// too; the 19.2.x line never got it.
    pub fn matches_any_mathml_href(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 28),
            Self::new(21, 2, 20),
            Self::new(22, 0, 1),
            Self::new(22, 1, 0).with_prerelease(Prerelease::Next(0)),
        ])
    }

    /// Check if this version's security lookup falls back from the
    /// `:svg:` / `:math:` table to the HTML table (`<svg><iframe [src]>` is a
    /// resource URL), and marks iframe `credentialless` as security
    /// sensitive.
    ///
    /// `angular/angular@32d7315094` and `angular/angular@0152e3cbdf`, both
    /// first in 22.0.2 and 22.1.0-next.1.
    pub fn uses_22_0_2_security_schema(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 0, 2),
            Self::new(22, 1, 0).with_prerelease(Prerelease::Next(1)),
        ])
    }

    /// Check if this version looks up an SVG animation element written
    /// outside `<svg>` (no namespace) in the SVG table.
    ///
    /// `angular/angular@7168bed663`, first in 22.1.5 and 22.2.0-next.5.
    pub fn validates_svg_animation_outside_svg(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 1, 5),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(5)),
        ])
    }

    /// Check if this version computes host binding security contexts against
    /// every possible concrete host element instead of only the declaring
    /// selector.
    ///
    /// `angular/angular@d06e3748b7`, first in 20.3.28, 21.2.20, 22.1.0 and
    /// 22.2.0-next.0. No 22.0.x release has it.
    pub fn sanitizes_host_bindings_on_concrete_hosts(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 28),
            Self::new(21, 2, 20),
            Self::new(22, 1, 0),
            Self::new(22, 2, 0).with_prerelease(Prerelease::Next(0)),
        ])
    }

    /// Check if a host `[aria-*]` binding becomes an attribute binding when
    /// bindings are specialized (v20.3.3+ / v21.0.0-next.5+), so it is emitted
    /// as `ɵɵattribute("aria-x", ...)` after the `ɵɵdomProperty` calls.
    ///
    /// `angular/angular@f008045ded` (#63925, first in 21.0.0-next.5) and its
    /// 20.3.x backport `angular/angular@542cd0019a` (#64089, first in 20.3.3).
    /// They replace the rule of
    /// [`AngularVersion::reifies_host_aria_properties_as_attributes`].
    ///
    /// The same change applies to DomOnly templates, and makes a template
    /// `[ariaLabel]` binding a plain `ɵɵproperty` again (verified against the
    /// published `@angular/compiler@20.3.2`, `@20.3.3`, `@21.0.0-next.4` and
    /// `@21.0.0-next.5`).
    pub fn specializes_host_aria_attributes(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 3),
            Self::new(21, 0, 0).with_prerelease(Prerelease::Next(5)),
        ])
    }

    /// Check if a host property binding whose name starts with `aria` (and
    /// is longer) is written as `ɵɵattribute(ariaAttrName(name), ...)` when
    /// it is reified, in the place of its `ɵɵdomProperty` call
    /// (v20.2.0-next.2 to v20.3.2, v21.0.0-next.0 to v21.0.0-next.4).
    ///
    /// `angular/angular@4138aca91f` (#62630) added it in 20.2.0-next.2;
    /// [`AngularVersion::specializes_host_aria_attributes`] replaced it.
    ///
    /// In the same versions a template property with such a name is
    /// `ɵɵariaProperty(name, ...)` in Full mode and
    /// `ɵɵattribute(ariaAttrName(name), ...)` in DomOnly mode.
    pub fn reifies_host_aria_properties_as_attributes(&self) -> bool {
        !self.specializes_host_aria_attributes()
            && self.cmp_release(&Self::new(20, 2, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if this version's constant pool has a key for `void a`. Before, Angular throws for
    /// one in an array or object literal of a template (`[a, void 1]`).
    ///
    /// First in 22.2.6 and 22.3.0-rc.0 (`GenericKeyFn` of the published `@angular/compiler`
    /// packages); not in 22.2.5, 22.3.0-next.4 or the last release of an older line.
    pub fn pools_void_expressions(&self) -> bool {
        self.fixed_since(&[
            Self::new(22, 2, 6),
            Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0)),
        ])
    }

    /// Check if this version reports a `[]` / `()` host key ("Property name
    /// is missing in binding" / "Event name is missing in binding").
    ///
    /// Older versions sort host keys with
    /// `HOST_REG_EXP = /^(?:\[([^\]]+)\])|(?:\(([^\)]+)\))$/`, which needs a
    /// name, so `[]` and `()` are plain host attributes there. 21.2.8 and
    /// 22.0.0-next.7 replaced it with `startsWith` / `endsWith` checks.
    pub fn reports_empty_host_binding_names(&self) -> bool {
        self.fixed_since(&[
            Self::new(21, 2, 8),
            Self::new(22, 0, 0).with_prerelease(Prerelease::Next(7)),
        ])
    }

    /// Check if this version rejects a template binding to an event attribute
    /// (`[attr.onclick]`, `bind-attr.onclick`, `attr.onclick="{{x}}"`,
    /// `*attr.onclick="x"`): "Binding to event attribute 'onclick' is disallowed
    /// for security reasons, please use (click)=...". The same versions check the `host`
    /// (`[onclick]`, `[attr.onclick]`).
    ///
    /// First in 20.3.20, 21.2.13 and 22.0.0-next.12; not in 20.3.19, 21.2.12,
    /// 22.0.0-next.11 or any 19.x, 20.0-20.2 or 21.0-21.1 release (published
    /// `@angular/compiler` packages, `parseTemplate`).
    pub fn rejects_template_event_attribute_bindings(&self) -> bool {
        self.fixed_since(&[
            Self::new(20, 3, 20),
            Self::new(21, 2, 13),
            Self::new(22, 0, 0).with_prerelease(Prerelease::Next(12)),
        ])
    }

    /// Check if a template attribute name loses a case-insensitive `data-` prefix
    /// before its binding syntax is read (`normalizeAttributeName`), so
    /// `data-[title]="x"` is `[title]="x"`.
    ///
    /// Removed in 22.0.0-next.0; every published 19.x, 20.x and 21.x compiler
    /// (21.2.27 too) still strips it (published `@angular/compiler` packages).
    pub fn strips_data_attribute_prefix(&self) -> bool {
        self.cmp_release(&Self::new(22, 0, 0).with_prerelease(Prerelease::Next(0))).is_lt()
    }

    /// Check if the compiler reads the `signals` flag of a decorator and emits
    /// `signals: true`. Removed in 22.3.0-rc.0; still in 22.3.0-next.4.
    pub fn reads_signals_flag(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_lt()
    }

    /// Check if a definition lists `ɵɵInputTransformsFeature` for an input with
    /// a transform. The runtime of these versions runs the transforms only
    /// through it. Removed in 19.1.7 and 19.2.0-rc.0.
    pub fn needs_input_transforms_feature(&self) -> bool {
        !self.fixed_since(&[
            Self::new(19, 1, 7),
            Self::new(19, 2, 0).with_prerelease(Prerelease::Rc(0)),
        ])
    }

    /// Check if a directive with a `ɵngControlCreate` method gets
    /// `ɵɵControlFeature`. First in 21.2.0-next.2.
    pub fn supports_control_feature(&self) -> bool {
        self.cmp_release(&Self::new(21, 2, 0).with_prerelease(Prerelease::Next(2))).is_ge()
    }

    /// Check if the template check of
    /// [`AngularVersion::rejects_template_event_attribute_bindings`] reads a
    /// namespaced name: it tests the local name after the last `:`
    /// (`[attr.xlink:onclick]`, `[:xlink:onclick]`) and rejects a name that
    /// starts with a colon (`[attr.:foo]`, `[:foo]`).
    ///
    /// First in 22.3.0-rc.0; not in 22.3.0-next.4, 22.2.7, 21.2.27 or 20.3.36
    /// (published `@angular/compiler` packages, `parseTemplate`).
    pub fn rejects_namespaced_event_attribute_bindings(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_ge()
    }

    /// Check if a template binding to `[:ns:name]` is an attribute binding
    /// (`[:xlink:href]="x"` is `ɵɵattribute('href', ctx.x, null, 'xlink')`), as
    /// `createBoundElementProperty` makes it when `splitNsName` finds a namespace.
    /// Before, it was `ɵɵproperty(':xlink:href', ctx.x)`.
    ///
    /// First in 22.3.0-rc.0; not in 22.3.0-next.4, 22.2.7, 21.2.27 or 20.3.36
    /// (published `@angular/compiler` packages, JIT facade).
    pub fn binds_namespaced_names_as_attributes(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_ge()
    }

    /// Check if `verifyHostBindings` reads a namespaced host binding name: it
    /// tests the local name after the last `:` (`[attr.xlink:onclick]`), skips
    /// `class.` / `style.` names and rejects a name that starts with a colon
    /// (`[attr.:foo]`, `[:foo]`). ngtsc also runs it for each `@HostBinding`.
    ///
    /// First in 22.3.0-rc.0 (`@angular/compiler` and `@angular/compiler-cli`);
    /// not in 22.3.0-next.4, 22.2.7, 21.2.27 or 20.3.36.
    pub fn verifies_namespaced_host_bindings(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_ge()
    }

    /// Check if the parser of a template forgets the errors of one binding before the next one
    /// (v20.1.0-next.0+, `angular/angular@5a76826d26`). Before, no later two-way binding is found
    /// to be valid.
    pub fn forgets_expression_errors(&self) -> bool {
        self.fixed_since(&[Self::new(20, 1, 0).with_prerelease(Prerelease::Next(0))])
    }

    /// Check if the linker verifies a partial declaration's host bindings: its
    /// `toR3DirectiveMeta` runs `verifyHostBindings` and throws a
    /// `FatalLinkerError` (22.3.0-rc.0+; not in 22.3.0-next.5, 22.2.7 or 21.2.26).
    pub fn links_with_host_binding_checks(&self) -> bool {
        self.cmp_release(&Self::new(22, 3, 0).with_prerelease(Prerelease::Rc(0))).is_ge()
    }

    /// Whether a fix is in this version, given the first fixed release on
    /// each release line, oldest line first.
    ///
    /// A version on a listed `major.minor` line compares against that line's
    /// cutoff; a version newer than every listed line has the fix; a version
    /// on any other line does not.
    pub fn fixed_since(&self, cutoffs: &[AngularVersion]) -> bool {
        if let Some(cutoff) =
            cutoffs.iter().find(|c| c.major == self.major && c.minor == self.minor)
        {
            return self.cmp_release(cutoff).is_ge();
        }
        cutoffs.last().is_some_and(|newest| (self.major, self.minor) > (newest.major, newest.minor))
    }

    /// Orders two versions, a stable release sorting after its prereleases.
    fn cmp_release(&self, other: &AngularVersion) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.prerelease, other.prerelease) {
                (None, None) => std::cmp::Ordering::Equal,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (Some(_), None) => std::cmp::Ordering::Less,
                (Some(a), Some(b)) => a.cmp(&b),
            })
    }

    /// Parse a version string like "19.0.0" or "19.0.0-rc.1".
    ///
    /// The `-next.N` / `-rc.N` prerelease tag is retained; any other suffix
    /// parses to [`Prerelease::Other`]. Returns `None` if the version string
    /// is invalid.
    pub fn parse(version_str: &str) -> Option<Self> {
        // Handle placeholder version (means latest/head)
        if version_str == "0.0.0-PLACEHOLDER" {
            return Some(Self::new(u32::MAX, 0, 0)); // Treat as latest
        }

        // "19.0.0-rc.1" -> base "19.0.0", prerelease tag "rc.1"
        let (base_version, prerelease) = match version_str.split_once('-') {
            Some((base, tag)) => (base, Some(Prerelease::parse(tag))),
            None => (version_str, None),
        };

        let mut parts = base_version.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

        let mut version = Self::new(major, minor, patch);
        version.prerelease = prerelease;
        Some(version)
    }
}

/// View encapsulation strategy for component styles.
///
/// Matches Angular's `ViewEncapsulation` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewEncapsulation {
    /// Emulated encapsulation using attribute selectors.
    /// This is the default behavior.
    #[default]
    Emulated,
    /// No encapsulation - styles are global.
    None,
    /// Native Shadow DOM encapsulation.
    ShadowDom,
    /// Shadow DOM without the document's global styles. Angular v21+.
    ExperimentalIsolatedShadowDom,
}

/// Change detection strategy for the component.
///
/// Matches Angular's `ChangeDetectionStrategy` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChangeDetectionStrategy {
    /// Only check when inputs change or events are triggered. Angular v22's
    /// default strategy (`OnPush = 0`).
    #[default]
    OnPush,
    /// Check the component on every change detection cycle (`Eager = 1`). The
    /// member introduced in Angular v22 to replace `Default`.
    Eager,
    /// Check the component on every change detection cycle. The pre-v22 spelling
    /// (`Default = 1`), kept distinct from [`Eager`] so partial declarations
    /// preserve the exact `ChangeDetectionStrategy` member the author wrote —
    /// emitting `Eager` for an older Angular target would reference a member
    /// that does not exist there.
    ///
    /// [`Eager`]: ChangeDetectionStrategy::Eager
    Default,
}

/// Metadata extracted from an `@Component` decorator.
///
/// This represents all the configuration properties that can be
/// specified in the `@Component({...})` decorator.
#[derive(Debug)]
pub struct ComponentMetadata<'a> {
    /// The name of the component class.
    pub class_name: Ident<'a>,

    /// The span of the class declaration.
    pub class_span: Span,

    /// Where the class has its name.
    pub class_name_span: Span,

    /// Where TypeScript puts the class name's `pos`: the end of the `class`
    /// keyword. `setClassDebugInfo`'s `lineNumber` is its line.
    pub class_name_pos: u32,

    /// The CSS selector for this component.
    pub selector: Option<Ident<'a>>,

    /// Inline template string.
    pub template: Option<Ident<'a>>,

    /// Where the inline template's text sits in the source file, when it is written as
    /// a single string or template literal. Used to point template errors at the file.
    pub template_span: Option<Span>,

    /// URL to an external template file.
    pub template_url: Option<Ident<'a>>,

    /// Inline styles array.
    pub styles: Vec<'a, Ident<'a>>,

    /// `false` when the decorator had a `styles` field the static evaluator
    /// could not resolve (e.g. an import `resolveImportedValues` does not
    /// cover): `styles` is then empty and must not be read as "no styles".
    /// `true` when `styles` was absent or fully evaluated.
    pub styles_resolved: bool,

    /// How many of `styles`, from the start, are the contents of `style_urls`.
    pub url_styles_len: usize,

    /// The control directive definition of a `ɵngControlCreate` method.
    pub control_create: Option<crate::directive::ControlCreate<'a>>,

    /// URLs to external stylesheet files.
    pub style_urls: Vec<'a, Ident<'a>>,

    /// Whether this is a standalone component.
    pub standalone: bool,

    /// View encapsulation mode.
    pub encapsulation: ViewEncapsulation,

    /// Change detection strategy, or `None` when the decorator does not specify
    /// one (so the runtime's version-dependent default applies).
    pub change_detection: Option<ChangeDetectionStrategy>,

    /// Host bindings and listeners.
    pub host: Option<HostMetadata<'a>>,

    /// Component imports (for standalone components).
    pub imports: Vec<'a, Ident<'a>>,

    /// The class `@defer` may lazy-load for each element of the `imports`
    /// array literal, by position: `X`, or `forwardRef(() => X)` with
    /// `@angular/core`'s `forwardRef` (which [`Self::imports`] leaves out),
    /// as ngtsc resolves them through its `forwardRefResolver`; `None` for
    /// anything else, such as `X as any`, which ngtsc keeps eager. Each class
    /// comes with the span of its identifier in the array.
    pub import_entry_classes: Vec<'a, Option<(Ident<'a>, Span)>>,

    /// The classes `imports` names, flattened the way ngtsc's partial
    /// evaluator resolves it without type information: through nested arrays,
    /// spreads and same-file `const` arrays (`imports: IMPORTS`), and with
    /// `ns.Cmp` members. Partial compilation lists them in `dependencies`. Unlike [`Self::import_entry_classes`], these may come
    /// from outside the array literal, so `@defer` lists them in its blocks'
    /// dependency functions but lazy-loads only the classes that one of
    /// those entries names.
    pub import_refs: Vec<'a, ImportRef<'a>>,

    /// Exported names for template references.
    ///
    /// In Angular, `exportAs` can be a comma-separated string (e.g., "foo, bar"),
    /// which is split into an array and emitted as `exportAs: ["foo", "bar"]`.
    pub export_as: Vec<'a, Ident<'a>>,

    /// The decorator's `preserveWhitespaces`, or `None` when it does not set
    /// one and the project-wide `TransformOptions::preserve_whitespaces`
    /// applies.
    pub preserve_whitespaces: Option<bool>,

    /// The decorator's `interpolation`, for a version that reads it.
    pub interpolation: Option<InterpolationMarkers<'a>>,

    /// Constructor parameter dependencies for DI.
    ///
    /// - `Some(deps)`: Constructor exists, deps contains parameters to inject
    /// - `None`: No constructor found, use inherited factory pattern
    ///
    /// This distinction is important because:
    /// - `Some([])` (empty vec) = Constructor with 0 params → `new Class()`
    /// - `None` = No constructor → Use `ɵɵgetInheritedFactory` IIFE pattern
    pub constructor_deps: Option<Vec<'a, R3DependencyMetadata<'a>>>,

    /// Inputs of the component (@Input decorators).
    ///
    /// Extracted from class property decorators like:
    /// - `@Input() value: string;`
    /// - `@Input('alias') value: string;`
    /// - `@Input({ required: true }) value: string;`
    pub inputs: Vec<'a, R3InputMetadata<'a>>,

    /// Outputs of the component (@Output decorators).
    ///
    /// Each entry is a tuple of (class_property_name, binding_property_name).
    /// Extracted from class property decorators like:
    /// - `@Output() valueChange = new EventEmitter<string>();`
    /// - `@Output('changed') valueChange = new EventEmitter<string>();`
    pub outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,

    // =========================================================================
    // Feature-related fields
    // See: packages/compiler/src/render3/view/compiler.ts:119-161
    // =========================================================================
    /// Providers for dependency injection.
    ///
    /// Corresponds to the `providers` property in `@Component`.
    /// Used to generate `ɵɵProvidersFeature`.
    ///
    /// Stores the full expression (e.g., `[{provide: TOKEN, useFactory: Factory}]`)
    /// not just identifier names.
    pub providers: Option<OutputExpression<'a>>,

    /// View providers for dependency injection.
    ///
    /// Corresponds to the `viewProviders` property in `@Component`.
    /// Used with `providers` to generate `ɵɵProvidersFeature`.
    ///
    /// Stores the full expression similar to `providers`.
    pub view_providers: Option<OutputExpression<'a>>,

    /// Host directives configuration.
    ///
    /// Corresponds to the `hostDirectives` property in `@Component`.
    /// Used to generate `ɵɵHostDirectivesFeature`.
    pub host_directives: Vec<'a, HostDirectiveMetadata<'a>>,

    /// Whether the component class extends another directive/component.
    ///
    /// When true, generates `ɵɵInheritDefinitionFeature` to inherit
    /// inputs, outputs, and host bindings from the parent class.
    pub uses_inheritance: bool,

    /// Lifecycle hooks implemented by the component.
    pub lifecycle: LifecycleMetadata,

    /// External stylesheet URLs that were resolved and need to be loaded.
    ///
    /// Corresponds to resolved `styleUrls`. Used to generate `ɵɵExternalStylesFeature`.
    pub external_styles: Vec<'a, Ident<'a>>,

    // =========================================================================
    // Template Dependency Fields
    // See: packages/compiler/src/render3/view/compiler.ts:272-289
    // =========================================================================
    /// Template dependencies (directives and pipes used in the template).
    ///
    /// These are extracted from the template during compilation and
    /// used to generate the `dependencies` field in the component definition.
    pub declarations: Vec<'a, TemplateDependency<'a>>,

    /// How to emit the declarations list.
    ///
    /// Determines whether dependencies are emitted directly, wrapped in
    /// a closure (for forward references), or resolved at runtime.
    pub declaration_list_emit_mode: DeclarationListEmitMode,

    /// Raw imports expression for standalone components (local compilation).
    ///
    /// Used with `RuntimeResolved` emit mode to pass the imports array
    /// to `ɵɵgetComponentDepsFactory` at runtime.
    ///
    /// This stores the full expression from the `imports` property, which can be:
    /// - An array literal: `[AsyncPipe, DatePipe]`
    /// - A variable reference: `MY_IMPORTS`
    /// - A spread expression: `[...SHARED_IMPORTS, MyPipe]`
    pub raw_imports: Option<OutputExpression<'a>>,

    /// How many `forwardRef`s around each other have a list in them in [`Self::raw_imports`]
    /// (`forwardRef(() => [A, B])`), which the runtime does not read.
    pub forwarded_lists: u8,

    /// Local identifiers from the `@Component.deferredImports` array.
    ///
    /// Each entry is a class binding the user explicitly opted into
    /// lazy-loading via `@defer` blocks. The compiler wires them into the
    /// per-component deferrable-dependencies resolver function emitted as
    /// the third argument of `ɵɵdefer(...)`, and never includes them in the
    /// eager dependency surface.
    ///
    /// Mirrors Angular's `analysis.explicitlyDeferredTypes` populated by
    /// `collectExplicitlyDeferredSymbols` in
    /// `packages/compiler-cli/src/ngtsc/annotations/component/src/handler.ts`.
    /// Local compilation reads this field; full compilation additionally
    /// derives candidates from template usage of `imports: [...]`, which
    /// requires cross-file selector info OXC doesn't have.
    pub deferred_imports: Vec<'a, Ident<'a>>,

    /// Which form `@Component.deferredImports` has, if it is known.
    pub deferred_imports_form: Option<DeferredImportsForm>,

    /// Where `@Component.foreignImports` (components of other frameworks) is, unless it is
    /// empty. The compiler does not support it.
    pub foreign_imports: Option<Span>,

    /// The `deferredImports` value, where ngtsc reports its errors.
    pub deferred_imports_span: Option<Span>,

    /// The object form of `@Component.deferredImports` (Angular v22.2+):
    /// each block name with the classes its list names, in source order.
    /// `deferred_imports` lists those it lazy-loads once.
    pub deferred_imports_by_block: Vec<'a, (Ident<'a>, Vec<'a, Ident<'a>>)>,

    /// The array form of `@Component.deferredImports`: the classes of the list, which each
    /// `@defer` block loads.
    pub deferred_import_list: Vec<'a, Ident<'a>>,

    /// The classes of `deferred_imports_by_block` or `deferred_import_list`
    /// that a block reads eagerly: `ns.X`, keyed so like `import_refs`, and
    /// the entries of a `const` list.
    pub deferred_import_refs: Vec<'a, ImportRef<'a>>,

    /// The classes of them that only a list of another file names, by the key they have there
    /// until they are named in this file.
    pub deferred_foreign_refs: std::vec::Vec<(Ident<'a>, crate::directive::ForeignRef)>,

    /// Every class `@Component.deferredImports` names, repeats included: how
    /// many of the source's references to an import it accounts for.
    pub deferred_import_mentions: Vec<'a, Ident<'a>>,

    /// `true` when the decorator provably brings nothing into the template's
    /// scope: `imports` and `deferredImports` are each absent or an empty
    /// array literal, and the config object has no spread that could add
    /// them. `false` when unknown.
    ///
    /// A standalone component whose scope is provably empty can only match
    /// itself in its template, which is what a full ngtsc build checks before
    /// compiling the template in DOM-only mode (`hasDirectiveDependencies` in
    /// `packages/compiler-cli/src/ngtsc/annotations/component/src/handler.ts`).
    pub imports_provably_empty: bool,

    /// Animation triggers for the component.
    ///
    /// Corresponds to the `animations` property in `@Component`.
    /// Generated as `data: {animation: [...]}` in the component definition.
    ///
    /// Stores the full expression (e.g., `[trigger('open', [transition(...)])]`)
    /// not just identifier names.
    pub animations: Option<OutputExpression<'a>>,

    /// Where `animations` is written.
    pub animations_span: Option<Span>,

    /// Schemas for the component.
    ///
    /// Corresponds to the `schemas` property in `@Component`.
    /// Common values are `CUSTOM_ELEMENTS_SCHEMA` and `NO_ERRORS_SCHEMA`.
    /// These are stored as identifier names.
    pub schemas: Vec<'a, Ident<'a>>,

    /// Whether this component uses signal-based inputs.
    ///
    /// This is set to `true` only when the decorator explicitly contains `signals: true`.
    /// When true, the component definition should include `signals: true`.
    ///
    /// See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:382-390
    pub is_signal: bool,
}

/// A class an `@Component.imports` value names (see
/// [`ComponentMetadata::import_refs`]).
#[derive(Debug, Clone, Copy)]
pub struct ImportRef<'a> {
    /// The name `@defer` knows the reference by: `name`, or `ns.name`.
    pub key: Ident<'a>,
    /// The `import * as ns` binding of an `ns.name` member.
    pub namespace: Option<Ident<'a>>,
    /// The identifier that names the class.
    pub name: Ident<'a>,
    /// The span of that identifier. ngtsc emits a reference to an imported
    /// class as a `WrappedNodeExpr` of the identifier it was read from, so
    /// two references are equivalent only when they come from the same node.
    pub span: Span,
    /// Whether it is written as `forwardRef(() => name)`.
    pub is_forward_reference: bool,
}

/// Metadata for a host directive.
///
/// Corresponds to TypeScript's `HostDirectiveDef` in the compiler.
/// See: packages/compiler/src/render3/view/compiler.ts:683-723
#[derive(Debug)]
pub struct HostDirectiveMetadata<'a> {
    /// The directive class name as written in this file: the class's own
    /// name, the local name of its import, or for `ns.X` the export name `X`.
    pub directive: Ident<'a>,

    /// The source module of the directive (e.g., "@angular/common", "./my-directive").
    /// Used to generate proper namespace aliases for imported host directives.
    /// `None` for local directives defined in the same file.
    pub source_module: Option<Ident<'a>>,

    /// The name `source_module` exports the class under, when it isn't
    /// `directive`: `H` for `import { H as P }`, `default` for a default
    /// import, `s-dir` for `import { "s-dir" as SDir }`.
    pub export_name: Option<Ident<'a>>,

    /// For `ns.X` read off `import * as ns`, the local name `ns`. It is only
    /// used when the namespace import has no `source_module`, to keep the
    /// reference as written.
    pub namespace: Option<Ident<'a>>,

    /// The members read off `directive`, for a class with no name of its own
    /// in this file: `["X"]` for `obj.X` with an imported `obj`.
    pub members: Vec<'a, Ident<'a>>,

    /// What this file refers to the class by, for the compiled output. `None`
    /// before 22.3.2, and for a class that comes from a value of another file.
    pub name_in_file: Option<NameInFile<'a>>,

    /// Input mappings: (publicName, internalName) pairs.
    /// Empty if no inputs are exposed.
    pub inputs: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Output mappings: (publicName, internalName) pairs.
    /// Empty if no outputs are exposed.
    pub outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Whether this is a forward reference (requires wrapping in a function).
    pub is_forward_reference: bool,

    /// Whether `inputs` or `outputs` was written, even as an empty array.
    /// ngtsc keeps those as non-null mappings, so the entry is passed to
    /// `ɵɵHostDirectivesFeature` as `{ directive }` instead of the bare class.
    pub has_mapping_keys: bool,
}

impl<'a> HostDirectiveMetadata<'a> {
    /// Create a new HostDirectiveMetadata.
    pub fn new(allocator: &'a oxc_allocator::Allocator, directive: Ident<'a>) -> Self {
        Self {
            directive,
            source_module: None,
            export_name: None,
            namespace: None,
            members: Vec::new_in(&allocator),
            name_in_file: None,
            inputs: Vec::new_in(&allocator),
            outputs: Vec::new_in(&allocator),
            is_forward_reference: false,
            has_mapping_keys: false,
        }
    }

    /// Check if this directive has input or output mappings.
    pub fn has_mappings(&self) -> bool {
        !self.inputs.is_empty() || !self.outputs.is_empty()
    }

    /// Set the source module for this host directive.
    pub fn with_source_module(mut self, source_module: Ident<'a>) -> Self {
        self.source_module = Some(source_module);
        self
    }
}

/// Lifecycle hooks metadata.
///
/// Tracks which lifecycle hooks are implemented by the component.
/// See: packages/compiler/src/render3/view/compiler.ts:143
#[derive(Debug, Clone, Copy, Default)]
pub struct LifecycleMetadata {
    /// Whether the component implements `ngOnChanges`.
    ///
    /// When true, generates `ɵɵNgOnChangesFeature` to enable
    /// the SimpleChanges tracking.
    pub uses_on_changes: bool,
}

// =============================================================================
// Template Dependencies
// See: packages/compiler/src/render3/view/api.ts:149-396
// =============================================================================

/// How `@Component.deferredImports` is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredImportsForm {
    /// `deferredImports: [A, B]`, before Angular v22.2.
    Array,
    /// `deferredImports: {blk: [A, B]}`, which `@defer (name blk)` picks
    /// (Angular v22.2+).
    Object,
}

/// How the declarations list (directives/pipes) is emitted.
///
/// See: packages/compiler/src/render3/view/api.ts:149-190
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DeclarationListEmitMode {
    /// The list of declarations is emitted directly.
    /// `dependencies: [MyDir, MyPipe]`
    #[default]
    Direct,

    /// Wrapped in a closure for forward references.
    /// `dependencies: function() { return [MyDir, ForwardDir]; }`
    Closure,

    /// Closure with resolveForwardRef mapping for JIT.
    /// `dependencies: function() { return [MyDir].map(ng.resolveForwardRef); }`
    ClosureResolved,

    /// Dependencies resolved at runtime using getComponentDepsFactory.
    /// Used in local compilation mode.
    /// `dependencies: ɵɵgetComponentDepsFactory(Component, rawImports)`
    RuntimeResolved,
}

/// Kind of template dependency.
///
/// See: packages/compiler/src/render3/view/api.ts:329-333
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateDependencyKind {
    /// A directive used in the template.
    Directive,
    /// A pipe used in the template.
    Pipe,
    /// An NgModule dependency.
    NgModule,
}

/// Metadata for a template dependency (directive or pipe).
///
/// See: packages/compiler/src/render3/view/api.ts:335-396
#[derive(Debug)]
pub struct TemplateDependency<'a> {
    /// The kind of dependency (directive, pipe, or NgModule).
    pub kind: TemplateDependencyKind,

    /// The type expression (class name or import reference).
    pub type_name: Ident<'a>,

    /// The source module of the dependency (e.g., "@angular/common", "./my-directive").
    /// Used to generate proper namespace aliases for imported dependencies.
    /// `None` for local dependencies defined in the same file.
    pub source_module: Option<Ident<'a>>,

    /// For directives: the CSS selector.
    pub selector: Option<Ident<'a>>,

    /// For directives: input property names.
    pub inputs: Vec<'a, Ident<'a>>,

    /// For directives: output property names.
    pub outputs: Vec<'a, Ident<'a>>,

    /// For directives: export names (exportAs).
    pub export_as: Vec<'a, Ident<'a>>,

    /// For directives: whether this is a component.
    pub is_component: bool,

    /// For pipes: the pipe name used in templates.
    pub pipe_name: Option<Ident<'a>>,

    /// Whether this is a forward reference.
    pub is_forward_reference: bool,

    /// The `import * as ns` binding the type is read through (`ns.Cmp`).
    pub type_namespace: Option<Ident<'a>>,
}

impl<'a> TemplateDependency<'a> {
    /// Create a new directive dependency.
    pub fn directive(
        allocator: &'a oxc_allocator::Allocator,
        type_name: Ident<'a>,
        selector: Ident<'a>,
        is_component: bool,
    ) -> Self {
        Self {
            kind: TemplateDependencyKind::Directive,
            type_name,
            source_module: None,
            selector: Some(selector),
            inputs: Vec::new_in(&allocator),
            outputs: Vec::new_in(&allocator),
            export_as: Vec::new_in(&allocator),
            is_component,
            pipe_name: None,
            is_forward_reference: false,
            type_namespace: None,
        }
    }

    /// Create a new pipe dependency.
    pub fn pipe(
        allocator: &'a oxc_allocator::Allocator,
        type_name: Ident<'a>,
        pipe_name: Ident<'a>,
    ) -> Self {
        Self {
            kind: TemplateDependencyKind::Pipe,
            type_name,
            source_module: None,
            selector: None,
            inputs: Vec::new_in(&allocator),
            outputs: Vec::new_in(&allocator),
            export_as: Vec::new_in(&allocator),
            is_component: false,
            pipe_name: Some(pipe_name),
            is_forward_reference: false,
            type_namespace: None,
        }
    }

    /// Mark this dependency as a forward reference.
    pub fn with_forward_reference(mut self) -> Self {
        self.is_forward_reference = true;
        self
    }

    /// Read the type through the `import * as ns` binding `namespace`.
    #[must_use]
    pub fn with_type_namespace(mut self, namespace: Ident<'a>) -> Self {
        self.type_namespace = Some(namespace);
        self
    }

    /// Set the source module for this dependency.
    pub fn with_source_module(mut self, source_module: Ident<'a>) -> Self {
        self.source_module = Some(source_module);
        self
    }
}

/// Host metadata for bindings and listeners.
///
/// Reference: packages/compiler/src/render3/view/api.ts - R3HostMetadata
#[derive(Debug)]
pub struct HostMetadata<'a> {
    /// Host property bindings: `{ '[class.active]': 'isActive' }`
    pub properties: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Static host attributes: `{ 'role': 'button' }`, as the expressions
    /// `hostAttrs` holds (a string literal, or the expression ngtsc emits for
    /// a value it can't evaluate).
    pub attributes: Vec<'a, (Ident<'a>, OutputExpression<'a>)>,

    /// Host event listeners: `{ '(click)': 'onClick()' }`
    pub listeners: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Special attribute for static class binding: `{ 'class': 'foo bar' }`
    /// Captured separately to generate class instructions during compilation.
    pub class_attr: Option<Ident<'a>>,

    /// Special attribute for static style binding: `{ 'style': 'color: red' }`
    /// Captured separately to generate style instructions during compilation.
    pub style_attr: Option<Ident<'a>>,
}

impl<'a> HostMetadata<'a> {
    /// Create a new empty HostMetadata.
    pub fn new(allocator: &'a oxc_allocator::Allocator) -> Self {
        Self {
            properties: Vec::new_in(&allocator),
            attributes: Vec::new_in(&allocator),
            listeners: Vec::new_in(&allocator),
            class_attr: None,
            style_attr: None,
        }
    }
}

impl<'a> ComponentMetadata<'a> {
    /// Create a new ComponentMetadata with default values.
    ///
    /// The `implicit_standalone` parameter determines the default value for `standalone`
    /// when not explicitly set in the decorator. This should be:
    /// - `true` for Angular v19+
    /// - `false` for Angular v18 and earlier
    /// - `true` when the Angular version is unknown (assume latest)
    pub fn new(
        allocator: &'a oxc_allocator::Allocator,
        class_name: Ident<'a>,
        class_span: Span,
        implicit_standalone: bool,
    ) -> Self {
        Self {
            class_name,
            class_span,
            class_name_span: Span::empty(0),
            class_name_pos: class_span.start,
            selector: None,
            template: None,
            template_span: None,
            template_url: None,
            styles: Vec::new_in(&allocator),
            styles_resolved: true,
            url_styles_len: 0,
            control_create: None,
            style_urls: Vec::new_in(&allocator),
            standalone: implicit_standalone,
            encapsulation: ViewEncapsulation::default(),
            change_detection: None,
            host: None,
            imports: Vec::new_in(&allocator),
            import_entry_classes: Vec::new_in(&allocator),
            import_refs: Vec::new_in(&allocator),
            export_as: Vec::new_in(&allocator),
            preserve_whitespaces: None,
            interpolation: None,
            constructor_deps: None,
            inputs: Vec::new_in(&allocator),
            outputs: Vec::new_in(&allocator),
            // Feature-related fields
            providers: None,
            view_providers: None,
            host_directives: Vec::new_in(&allocator),
            uses_inheritance: false,
            lifecycle: LifecycleMetadata::default(),
            external_styles: Vec::new_in(&allocator),
            // Template dependency fields
            declarations: Vec::new_in(&allocator),
            declaration_list_emit_mode: DeclarationListEmitMode::default(),
            raw_imports: None,
            forwarded_lists: 0,
            deferred_imports: Vec::new_in(&allocator),
            deferred_imports_form: None,
            foreign_imports: None,
            deferred_imports_span: None,
            deferred_imports_by_block: Vec::new_in(&allocator),
            deferred_import_list: Vec::new_in(&allocator),
            deferred_import_refs: Vec::new_in(&allocator),
            deferred_foreign_refs: std::vec::Vec::new(),
            deferred_import_mentions: Vec::new_in(&allocator),
            imports_provably_empty: false,
            animations: None,
            animations_span: None,
            schemas: Vec::new_in(&allocator),
            is_signal: false,
        }
    }

    /// Returns true if this component has an inline template.
    pub fn has_inline_template(&self) -> bool {
        self.template.is_some()
    }

    /// Returns true if this component has an external template.
    pub fn has_external_template(&self) -> bool {
        self.template_url.is_some()
    }

    /// Returns true if this component has any styles (inline or external).
    pub fn has_styles(&self) -> bool {
        !self.styles.is_empty() || !self.style_urls.is_empty()
    }

    /// Generate a unique component ID for HMR.
    ///
    /// Format: `{file_path}@{class_name}`
    pub fn component_id(&self, file_path: &str) -> String {
        format!("{}@{}", file_path, self.class_name)
    }
}

// Component scopes read across files for partial compilation (#655), by
// `CrossFileAnalyzer::component_scope` and `ng_module_component_scopes`.

/// The selector of a component or directive, as far as it can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectiveSelector {
    Is(String),
    /// It has none: no template uses it.
    Missing,
    /// Its decorator writes it in a way that can't be read.
    Unknown,
}

/// What a class of a scope is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeKind {
    /// A component or directive.
    Directive { selector: DirectiveSelector, is_component: bool },
    /// A pipe, with its name when it's a string.
    Pipe { name: Option<String> },
    /// An NgModule a standalone component imports.
    NgModule,
}

/// How the compiled file names a class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedName {
    /// A class the file declares, by its name.
    Local(String),
    /// The export `name` of the module `specifier`, which the file imports.
    Module { specifier: String, name: String },
}

/// The identifier, or `ns.name` of an `import * as ns`, by which the compiled file writes a class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenName {
    pub namespace: Option<String>,
    pub name: String,
    pub pos: u32,
}

/// A directive or pipe of a scope, named for the compiled file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeEntry {
    pub kind: ScopeKind,
    pub name: ImportedName,
}

/// The compilation scope of a component of another file that an NgModule declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleComponentScope {
    pub component: ImportedName,
    /// The file that declares it, and its name there.
    pub declaration: (String, String),
    /// Whether its file loads that of the NgModule: the class may not exist yet when this one runs.
    pub loads_back: bool,
    /// The scope that all components of the NgModule have.
    pub entries: std::rc::Rc<[ScopeEntry]>,
}

/// The scopes of the components that an NgModule declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeclaredScopes {
    /// The components of its file, which have the scope in their own definition.
    pub own: std::vec::Vec<String>,
    /// Those of other files.
    pub others: std::vec::Vec<ModuleComponentScope>,
    /// Whether a bundler finds the classes of `others`.
    pub is_whole: bool,
}

/// The directives and pipes that an NgModule exports, named for the compiled file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleExports {
    pub module: ImportedName,
    pub exports: std::vec::Vec<ImportedName>,
}

/// A class of the scope of a component: what ngtsc matches its template with.
#[derive(Debug, Clone, Default)]
pub struct ScopeClass {
    /// `None` when it can't be read what `imports` names here.
    pub kind: Option<ScopeKind>,
    /// The file that declares it, and its name there. Empty when they are not known.
    pub declaration: (String, String),
    /// The package it was reached through.
    pub owner: Option<String>,
    /// How the file writes it, when it does.
    pub written: Option<WrittenName>,
    /// The import of the class that `imports` names it by, which `@defer` may load instead.
    pub import: Option<String>,
}

impl ScopeClass {
    /// What ngtsc's messages call it.
    pub(crate) fn kind_name(&self) -> &'static str {
        match &self.kind {
            Some(ScopeKind::Directive { is_component: true, .. }) => "component",
            Some(ScopeKind::Pipe { .. }) => "pipe",
            Some(ScopeKind::NgModule) => "NgModule",
            _ => "directive",
        }
    }
}

/// The scope of a component: every class once, in ngtsc's order, without the component itself.
#[derive(Debug, Clone, Default)]
pub struct ComponentScope {
    pub classes: std::vec::Vec<ScopeClass>,
    /// Whether an entry of `imports` is a `forwardRef`.
    pub has_forward_ref: bool,
    /// The entries of `imports`, as it writes them, that may be lists or NgModules but can't be
    /// read.
    pub unread: std::vec::Vec<String>,
    /// The NgModules of `imports` whose `exports` can't be read, so that `classes` has none of them.
    pub unread_exports: std::vec::Vec<String>,
}

/// What a component says of a class that its template uses.
#[derive(Debug, Default)]
pub struct ScopeClassUse {
    /// `None` when the file can't import it.
    pub name: Option<ImportedName>,
    /// Why not, when ngtsc can't either.
    pub unnamed: Option<String>,
    /// Whether the file declares it after the component.
    pub is_declared_later: bool,
    /// Whether a class that takes an import of its own may not exist yet when the file runs: its
    /// file loads this one.
    pub loads_back: bool,
    pub bindings: std::sync::Arc<DirectiveBindings>,
}

/// The names templates know the inputs and outputs of a directive by, and its `exportAs`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DirectiveBindings {
    pub inputs: std::vec::Vec<String>,
    pub outputs: std::vec::Vec<String>,
    pub export_as: std::vec::Vec<String>,
}

/// A component whose scope is asked for.
#[derive(Debug, Clone, Copy)]
pub struct ScopedComponent<'m, 'a> {
    pub name: &'m str,
    /// Where its class ends: two functions may each declare one of the name.
    pub end: u32,
    pub standalone: bool,
    /// See [`ComponentMetadata::import_refs`].
    pub imports: &'m [ImportRef<'a>],
}

impl<'m, 'a> ScopedComponent<'m, 'a> {
    pub fn of(metadata: &'m ComponentMetadata<'a>) -> Self {
        Self {
            name: metadata.class_name.as_str(),
            end: metadata.class_span.end,
            standalone: metadata.standalone,
            imports: &metadata.import_refs,
        }
    }
}

/// Reads the scopes of the components of a file.
pub trait ComponentScopes {
    /// The scope of `component`. `None` when it is not standalone and no NgModule of its file
    /// declares it, or the scope of that one can't be read.
    fn scope(&self, component: ScopedComponent<'_, '_>) -> Option<ComponentScope>;

    /// What the declaration of a component whose class ends at `end` says of `class`.
    fn class_use(&self, class: &ScopeClass, end: u32) -> ScopeClassUse;

    /// Whether an import of the file that declares `class` closes a cycle of ngtsc's import graph.
    fn creates_cycle(&self, class: &ScopeClass) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_keeps_prerelease_tag() {
        assert_eq!(
            AngularVersion::parse("22.3.0-next.0"),
            Some(AngularVersion::new(22, 3, 0).with_prerelease(Prerelease::Next(0)))
        );
        assert_eq!(
            AngularVersion::parse("19.0.0-rc.1"),
            Some(AngularVersion::new(19, 0, 0).with_prerelease(Prerelease::Rc(1)))
        );
        // Unknown tags stay a prerelease (below the release) rather than being
        // dropped.
        assert_eq!(
            AngularVersion::parse("19.0.0-beta.2"),
            Some(AngularVersion::new(19, 0, 0).with_prerelease(Prerelease::Other))
        );
        assert_eq!(AngularVersion::parse("22.2.2"), Some(AngularVersion::new(22, 2, 2)));
        // Placeholder means latest/head: no prerelease, so every gate takes the
        // newest path.
        assert_eq!(
            AngularVersion::parse("0.0.0-PLACEHOLDER"),
            Some(AngularVersion::new(u32::MAX, 0, 0))
        );
    }

    /// Both 22.2.2 gates share the same cutoff, so they are exercised
    /// together: `>= 22.2.2` stable and `22.3.0-next.1+`, but not
    /// `22.3.0-next.0` or any earlier/unknown `22.3.0` prerelease — all of
    /// those were cut before the fixes landed on `main`.
    #[test]
    fn prerelease_gates_respect_22_3_0_next_1_cutoff() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in [
            parse("22.2.2"),
            parse("22.3.0-next.1"),
            parse("22.3.0-rc.0"),
            parse("22.3.0"),
            parse("23.0.0"),
            AngularVersion::new(u32::MAX, 0, 0),
        ] {
            assert!(version.drops_img_video_src_url_context(), "{version:?}");
            assert!(version.strips_namespaced_block_tag(), "{version:?}");
        }

        for version in [
            parse("22.2.1"),
            parse("22.3.0-next.0"),
            // Unknown tags parse to `Other` and sort below `next`/`rc`, so
            // hypothetical prereleases of 22.3.0 keep the old behavior.
            parse("22.3.0-beta.2"),
            parse("22.3.0-snapshot.9"),
            AngularVersion::new(22, 2, 0).with_prerelease(Prerelease::Next(5)),
        ] {
            assert!(!version.drops_img_video_src_url_context(), "{version:?}");
            assert!(!version.strips_namespaced_block_tag(), "{version:?}");
        }
    }

    /// Host `aria` bindings have three eras: plain DOM properties, then
    /// attributes chosen when reified (20.2.0-next.2 to 20.3.2 and
    /// 21.0.0-next.0 to next.4), then attributes chosen when bindings are
    /// specialized (20.3.3+, 21.0.0-next.5+).
    #[test]
    fn host_aria_eras_follow_each_release_line() {
        let parse = |s| AngularVersion::parse(s).unwrap();
        let era = |s| {
            let v = parse(s);
            match (
                v.reifies_host_aria_properties_as_attributes(),
                v.specializes_host_aria_attributes(),
            ) {
                (false, false) => 'A',
                (true, false) => 'B',
                (false, true) => 'C',
                (true, true) => panic!("{s} is in two eras"),
            }
        };
        for (version, expected) in [
            ("19.2.15", 'A'),
            ("20.1.8", 'A'),
            ("20.2.0-next.0", 'A'),
            ("20.2.0-next.1", 'A'),
            ("20.2.0-beta.1", 'A'),
            ("20.2.0-next.2", 'B'),
            ("20.2.0-rc.0", 'B'),
            ("20.2.0", 'B'),
            ("20.2.4", 'B'),
            ("20.3.0", 'B'),
            ("20.3.2", 'B'),
            ("20.3.3", 'C'),
            ("20.3.15", 'C'),
            ("21.0.0-next.0", 'B'),
            ("21.0.0-next.4", 'B'),
            ("21.0.0-next.5", 'C'),
            ("21.0.0-rc.0", 'C'),
            ("21.0.0", 'C'),
            ("21.2.1", 'C'),
            ("22.2.4", 'C'),
            ("0.0.0-PLACEHOLDER", 'C'),
        ] {
            assert_eq!(era(version), expected, "{version}");
        }
    }

    /// Security fixes backported per release line: a version on a listed line
    /// compares against that line's first fixed release, a newer line has the
    /// fix, and an unlisted older line (21.0.x, 21.1.x, 22.0.x for host
    /// bindings) never got it.
    #[test]
    fn security_backports_follow_each_release_line() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in
            ["20.3.28", "21.2.20", "22.1.0", "22.1.3", "22.2.0-next.0", "22.2.2", "23.0.0"]
        {
            assert!(parse(version).sanitizes_host_bindings_on_concrete_hosts(), "{version}");
        }
        for version in [
            "19.2.25",
            "20.2.9",
            "20.3.27",
            "21.0.9",
            "21.2.19",
            "22.0.8",
            "22.1.0-rc.0",
            "22.2.0-beta.1",
        ] {
            assert!(!parse(version).sanitizes_host_bindings_on_concrete_hosts(), "{version}");
        }

        for version in ["20.3.25", "21.2.17", "22.0.1", "22.1.0-next.0", "22.1.0-rc.1"] {
            assert!(parse(version).sanitizes_two_way_properties(), "{version}");
        }
        for version in ["19.2.25", "20.3.24", "21.1.5", "21.2.16", "22.0.0", "22.1.0-beta.1"] {
            assert!(!parse(version).sanitizes_two_way_properties(), "{version}");
        }

        assert!(parse("22.1.0-next.1").uses_22_0_2_security_schema());
        assert!(!parse("22.1.0-next.0").uses_22_0_2_security_schema());
        for version in ["20.3.28", "21.2.20", "21.2.25", "22.0.1", "22.1.0-next.0"] {
            assert!(parse(version).matches_any_mathml_href(), "{version}");
        }
        for version in ["19.2.25", "20.3.27", "21.2.19", "22.0.0"] {
            assert!(!parse(version).matches_any_mathml_href(), "{version}");
        }
        assert!(parse("22.2.0-next.5").validates_svg_animation_outside_svg());
        assert!(!parse("22.2.0-next.4").validates_svg_animation_outside_svg());
        assert!(!parse("22.0.8").validates_svg_animation_outside_svg());
    }

    #[test]
    fn incremental_hydration_runtime_starts_at_22_0_0_next_11() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in [
            parse("22.0.0-next.11"),
            parse("22.0.0-rc.0"),
            parse("22.0.0"),
            parse("22.1.0-next.0"),
            parse("23.0.0"),
            AngularVersion::new(u32::MAX, 0, 0),
        ] {
            assert!(version.supports_incremental_hydration_runtime(), "{version:?}");
        }

        for version in [
            parse("21.2.25"),
            parse("22.0.0-next.0"),
            parse("22.0.0-next.10"),
            // Unknown tags parse to `Other`, below `next`.
            parse("22.0.0-beta.1"),
        ] {
            assert!(!version.supports_incremental_hydration_runtime(), "{version:?}");
        }
    }

    #[test]
    fn dom_only_templates_start_at_20_1_0_next_3() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in [
            parse("20.1.0-next.3"),
            parse("20.1.0-rc.0"),
            parse("20.1.0"),
            parse("20.3.4"),
            parse("21.0.0-next.0"),
            parse("22.2.2"),
        ] {
            assert!(version.supports_dom_only_templates(), "{version:?}");
        }

        for version in [
            parse("19.2.0"),
            parse("20.0.7"),
            parse("20.1.0-next.2"),
            // Unknown tags parse to `Other`, below `next`.
            parse("20.1.0-beta.1"),
        ] {
            assert!(!version.supports_dom_only_templates(), "{version:?}");
        }
    }

    #[test]
    fn shadow_css_polyfills_end_at_22_0_0_rc_0() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in [
            parse("19.2.25"),
            parse("20.3.18"),
            parse("21.2.25"),
            parse("22.0.0-next.12"),
            // Unknown tags parse to `Other`, below `next`.
            parse("22.0.0-beta.1"),
        ] {
            assert!(version.uses_shadow_css_polyfills(), "{version:?}");
        }

        for version in [
            parse("22.0.0-rc.0"),
            parse("22.0.0"),
            parse("22.2.2"),
            parse("23.0.0"),
            AngularVersion::new(u32::MAX, 0, 0),
        ] {
            assert!(!version.uses_shadow_css_polyfills(), "{version:?}");
        }
    }

    #[test]
    fn minified_animation_declarations_from_22_1_4_and_22_2_0_next_4() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in [
            parse("21.2.27"),
            parse("22.0.8"),
            parse("22.1.0"),
            parse("22.1.3"),
            parse("22.2.0-next.3"),
        ] {
            assert!(!version.scopes_minified_animation_declarations(), "{version:?}");
        }

        for version in [
            parse("22.1.4"),
            parse("22.1.8"),
            parse("22.2.0-next.4"),
            parse("22.2.0-rc.0"),
            parse("22.2.1"),
            parse("22.3.0-next.0"),
            parse("23.0.0"),
        ] {
            assert!(version.scopes_minified_animation_declarations(), "{version:?}");
        }
    }

    #[test]
    fn selector_attrs_end_at_22_0_0_next_4() {
        let parse = |s| AngularVersion::parse(s).unwrap();

        for version in
            [parse("19.2.20"), parse("20.3.34"), parse("21.2.25"), parse("22.0.0-next.3")]
        {
            assert!(version.emits_selector_attrs(), "{version:?}");
        }

        for version in [
            parse("22.0.0-next.4"),
            parse("22.0.0-rc.0"),
            parse("22.0.0"),
            parse("22.2.2"),
            AngularVersion::new(u32::MAX, 0, 0),
        ] {
            assert!(!version.emits_selector_attrs(), "{version:?}");
        }
    }
}
