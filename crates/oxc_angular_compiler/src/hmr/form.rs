//! What the HMR code looks like in each version of Angular.

use crate::component::{AngularVersion, ViewEncapsulation};

/// A form of the HMR code: of the initializer, of the update function, and so of the call of
/// `ɵɵreplaceMetadata` that connects them, which is what a version of `@angular/core` accepts.
///
/// Each form goes on from the one before it.
///
/// Reference: `compileHmrInitializer` and `compileHmrUpdateCallback` of these versions
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum HmrForm {
    /// 19.0.1: the update function gets `@angular/core`, as `__ngCore__`, and the names of the
    /// file that it reads.
    Core,
    /// 19.0.2: it gets an array of all modules that the generated code reads.
    Modules,
    /// 19.1.0: the URL of the update module is resolved with `import.meta.url`.
    ResolvedUrl,
    /// 19.1.2: the URL is relative to the module of the component. `ɵɵreplaceMetadata` can
    /// update a component with a shadow root.
    RelativeUrl,
    /// 19.1.6: `ɵɵreplaceMetadata` also gets `import.meta` and the ID of the component, and sends
    /// `angular:invalidate` when an update fails.
    Invalidate,
    /// 19.2.12: `ɵɵgetReplaceMetadataURL` makes the URL.
    #[default]
    UrlFunction,
}

impl HmrForm {
    /// The form of `version`, the latest for `None`. A version has none when its
    /// `ɵɵreplaceMetadata` can't update a component: 19.0.0, where it calls a method that its
    /// renderer cache, a `Map`, doesn't have (`remove`), and the versions before.
    pub fn of(version: Option<AngularVersion>) -> Option<Self> {
        version.map_or_else(|| Some(Self::default()), |version| version.hmr_form())
    }

    /// The form of a component with `encapsulation`, or `None` when it gets no HMR code, so that
    /// the page is loaded again: `ɵɵreplaceMetadata` would throw.
    pub fn of_component(
        version: Option<AngularVersion>,
        encapsulation: ViewEncapsulation,
    ) -> Option<Self> {
        // Before 19.1.2 `recreateLView` attaches a second shadow root to the host.
        let has_shadow_root = matches!(
            encapsulation,
            ViewEncapsulation::ShadowDom | ViewEncapsulation::ExperimentalIsolatedShadowDom
        );
        Self::of(version).filter(|form| !has_shadow_root || *form >= Self::RelativeUrl)
    }

    /// The parameter of the update function that is `@angular/core`, when it gets no array of the
    /// modules.
    pub(crate) fn core_name(self) -> Option<&'static str> {
        (self == Self::Core).then_some("__ngCore__")
    }
}
