//! Ported from `@angular/compiler`, `src/directive_matching.ts`, and `createCssSelectorFromNode`
//! of `src/render3/view/util.ts`.
//!
//! The parser of selectors is that of `oxc_angular_compiler`, re-exported here: [`CssSelector`].

pub use oxc_angular_compiler::pipeline::selector::CssSelector;

use crate::t2_api::ElementOrTemplate;

/// Reads a list of selectors and allows to efficiently find the ones that match an element.
///
/// `T` is what each selector stands for: the ids of a directive and its host directives. The
/// order of the matches is part of the result, since it decides the order of the directives on a
/// node; it is upstream's, which looks at the element name, then at the classes and then at the
/// attributes, and each time at the complete selectors before the partial ones.
#[derive(Debug, Default)]
pub struct SelectorMatcher<T> {
    /// Not the real layout: this only holds the contexts until the maps are ported.
    contexts: Vec<T>,
}

impl<T> SelectorMatcher<T> {
    /// A matcher without selectors.
    pub fn new() -> Self {
        Self { contexts: Vec::new() }
    }

    /// Add an object that can be found later on by calling `match_selector`.
    ///
    /// The selectors are the parts of one comma separated selector: a node that matches more than
    /// one of them gets the context once (`SelectorListContext`).
    #[expect(clippy::needless_pass_by_value, unused_variables, reason = "not ported yet")]
    pub fn add_selectables(&mut self, css_selectors: Vec<CssSelector>, callback_context: T) {
        self.contexts.push(callback_context);
    }

    /// Find the objects that have been added via `add_selectables` whose css selector is contained
    /// in the given css selector (`match`). Returns whether there was one.
    ///
    /// Takes `&self`, so that one matcher can serve the templates of a scope on many threads. The
    /// `alreadyMatched` flags of upstream's `SelectorListContext`s are therefore state of the call.
    #[expect(clippy::todo, unused_variables, reason = "not ported yet")]
    pub fn match_selector<'m>(
        &'m self,
        css_selector: &CssSelector,
        matched_callback: impl FnMut(&'m CssSelector, &'m T),
    ) -> bool {
        todo!("port SelectorMatcher.match")
    }
}

/// Finds directives by the name of their class, for selectorless templates, and foreign
/// components by theirs.
#[derive(Clone, Debug, Default)]
pub struct SelectorlessMatcher<T> {
    registry: rustc_hash::FxHashMap<String, Vec<T>>,
}

impl<T> SelectorlessMatcher<T> {
    /// A matcher of the names in `registry`.
    pub fn new(registry: impl IntoIterator<Item = (String, Vec<T>)>) -> Self {
        Self { registry: registry.into_iter().collect() }
    }

    /// The entries of a name (`match`).
    pub fn match_name(&self, name: &str) -> &[T] {
        self.registry.get(name).map_or(&[], Vec::as_slice)
    }
}

/// Creates a `CssSelector` from an element or template, for directive matching and content
/// projection.
///
/// Upstream collects the attributes in an object first, so an attribute that is there twice keeps
/// its first place and has its last value. A key that reads as an array index, such as `[0]`, is
/// moved to the front.
#[expect(clippy::todo, unused_variables, reason = "not ported yet")]
pub fn create_css_selector_from_node(node: ElementOrTemplate<'_, '_>) -> CssSelector {
    todo!("port createCssSelectorFromNode")
}
