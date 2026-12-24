//! Ported from `@angular/compiler`, `src/directive_matching.ts`, and `createCssSelectorFromNode`
//! of `src/render3/view/util.ts`.
//!
//! The parser of selectors is that of `oxc_angular_compiler`, re-exported here: [`CssSelector`].

use std::borrow::Cow;
use std::sync::Arc;

use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3TemplateAttr, R3TextAttribute,
};
use oxc_angular_compiler::is_js_whitespace;
use oxc_angular_compiler::parser::html::split_ns_name;
pub use oxc_angular_compiler::pipeline::selector::CssSelector;
use rustc_hash::FxHashMap;

use crate::changes::{Change, Changes};
use crate::t2_api::ElementOrTemplate;

/// JavaScript's `toLowerCase`, without a copy if there is nothing to change.
pub(crate) fn to_lower_case(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|byte| byte.is_ascii_uppercase() || !byte.is_ascii()) {
        Cow::Owned(text.to_lowercase())
    } else {
        Cow::Borrowed(text)
    }
}

/// The attributes of a selector, as names and values.
fn pairs(attrs: &[String]) -> &[[String; 2]] {
    attrs.as_chunks().0
}

/// The `CssSelector` of an element, which the selectors of directives are matched with.
///
/// Upstream has one class for both. This one borrows everything from the node: the values of
/// attributes are in lowercase in upstream's class, but [`SelectorMatcher`] only needs that for
/// the few that a selector asks for, and does it then.
#[derive(Clone, Debug, Default)]
pub struct NodeSelector<'n> {
    element: Option<&'n str>,
    /// In lowercase.
    class_names: Vec<Cow<'n, str>>,
    /// Names and values, the values as they are in the template.
    attrs: Vec<(&'n str, &'n str)>,
}

impl<'n> From<&'n CssSelector> for NodeSelector<'n> {
    fn from(selector: &'n CssSelector) -> Self {
        Self {
            element: selector.element.as_deref(),
            class_names: selector.class_names.iter().map(|name| Cow::from(name.as_str())).collect(),
            attrs: pairs(&selector.attrs).iter().map(|[name, value]| (&**name, &**value)).collect(),
        }
    }
}

/// Whether `name` is an attribute for i18n (`isI18nAttribute`).
fn is_i18n_attribute(name: &str) -> bool {
    name.strip_prefix("i18n").is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// Whether a tag is `<ng-template>`, regardless of the namespace (`isNgTemplate`).
pub(crate) fn is_ng_template(tag_name: &str) -> bool {
    split_ns_name(tag_name).1 == "ng-template"
}

/// Whether the attributes of a tag are what the directives of a template are found by. If not, it
/// is the tag of an element with a structural directive.
pub fn is_explicit_ng_template(tag_name: Option<&str>, changes: Changes) -> bool {
    let is_there = |name| {
        name == "ng-template"
            || changes.has(Change::NgTemplatesInNamespaces) && is_ng_template(name)
    };
    tag_name.is_some_and(is_there)
}

/// The number that a key of an object stands for if it is an array index. JavaScript lists these
/// keys before the others, in the order of the numbers.
fn array_index(key: &str) -> Option<u32> {
    let is_canonical = key == "0" || key.starts_with(|c: char| matches!(c, '1'..='9'));
    let is_number = is_canonical && key.bytes().all(|byte| byte.is_ascii_digit());
    key.parse().ok().filter(|&index| is_number && index != u32::MAX)
}

impl<'n> NodeSelector<'n> {
    /// Makes this the selector of `node`. Keeps the memory, so that one selector can be used for
    /// all nodes of a template.
    ///
    /// Returns the first name that upstream throws `Unsupported format` for, because it starts with
    /// a colon and has no second one. The selector has such a name as it is.
    pub(crate) fn assign(
        &mut self,
        node: ElementOrTemplate<'n, '_>,
        changes: Changes,
    ) -> Option<&'n str> {
        self.class_names.clear();
        self.attrs.clear();
        let element_name = match node {
            ElementOrTemplate::Element(node) => {
                self.collect_attributes(&node.attributes, &node.inputs, &node.outputs);
                node.name.as_str()
            }
            ElementOrTemplate::Template(node) => {
                if is_explicit_ng_template(node.tag_name.as_deref(), changes) {
                    self.collect_attributes(&node.attributes, &node.inputs, &node.outputs);
                } else {
                    for attribute in &node.template_attrs {
                        let (R3TemplateAttr::Bound(R3BoundAttribute { name, .. })
                        | R3TemplateAttr::Text(R3TextAttribute { name, .. })) = attribute;
                        self.set_attribute(name.as_str(), "");
                    }
                }
                "ng-template"
            }
        };
        if self.attrs.iter().any(|(name, _)| array_index(name).is_some()) {
            self.attrs.sort_by_key(|(name, _)| array_index(name).unwrap_or(u32::MAX));
        }

        let mut unsupported = None;
        let mut without_namespace = |name: &'n str| {
            let (namespace, local_name) = split_ns_name(name);
            if namespace.is_none() && name.starts_with(':') {
                unsupported = unsupported.or(Some(name));
            }
            local_name
        };
        self.element = Some(without_namespace(element_name));
        for (name, value) in &mut self.attrs {
            if name.eq_ignore_ascii_case("class") {
                let classes = value.split(is_js_whitespace).filter(|name| !name.is_empty());
                self.class_names.extend(classes.map(to_lower_case));
            }
            *name = without_namespace(name);
        }
        unsupported
    }

    /// Collects what `getAttrsForDirectiveMatching` does for elements.
    fn collect_attributes(
        &mut self,
        attributes: &'n [R3TextAttribute<'_>],
        inputs: &'n [R3BoundAttribute<'_>],
        outputs: &'n [R3BoundEvent<'_>],
    ) {
        for attribute in attributes {
            if !is_i18n_attribute(&attribute.name) {
                self.set_attribute(attribute.name.as_str(), attribute.value.as_str());
            }
        }
        for input in inputs {
            if matches!(input.binding_type, BindingType::Property | BindingType::TwoWay) {
                self.set_attribute(input.name.as_str(), "");
            }
        }
        for output in outputs {
            self.set_attribute(output.name.as_str(), "");
        }
    }

    /// `attributesMap[name] = value` in JavaScript, except for the order of array indices.
    fn set_attribute(&mut self, name: &'n str, value: &'n str) {
        // The setter of the prototype, which ignores strings.
        if name == "__proto__" {
            return;
        }
        match self.attrs.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) => *known = value,
            None => self.attrs.push((name, value)),
        }
    }

    /// Whether `selector` is contained in this, for the selectors in a `:not`. Upstream makes a
    /// matcher of them for each node (`createNotMatcher`), which finds the same.
    fn contains(&self, selector: &CssSelector) -> bool {
        let CssSelector { element, class_names, attrs, not_selectors: _ } = selector;
        // Upstream's matcher registers nothing for an empty selector.
        if element.is_none() && class_names.is_empty() && attrs.is_empty() {
            return false;
        }
        element.as_deref().is_none_or(|name| self.element == Some(name))
            && class_names.iter().all(|name| self.class_names.contains(&Cow::from(name)))
            && pairs(attrs).iter().enumerate().all(|(index, [name, value])| {
                let is_star = value == "*" && index == attrs.len() / 2 - 1;
                self.attrs.iter().any(|&(known, known_value)| {
                    known == name
                        && (value.is_empty() || is_star || to_lower_case(known_value) == *value)
                })
            })
    }
}

/// Reads a list of selectors and allows to efficiently find the ones that match an element.
///
/// `T` is what each selector stands for: the ids of a directive and its host directives. The
/// order of the matches is part of the result, since it decides the order of the directives on a
/// node; it is upstream's, which looks at the element name, then at the classes and then at the
/// attributes, and each time at the complete selectors before the partial ones.
///
/// Like upstream's, it calls back more than once for a selector that matches in several ways: `.a`
/// on `class="a a"`, or `[a=*]`, whose value is the one that stands for any.
#[derive(Debug)]
pub struct SelectorMatcher<T> {
    /// The calls of `add_selectables`.
    lists: Vec<(Arc<[CssSelector]>, T)>,
    selectables: Vec<SelectorContext>,
    root: Step,
}

/// A selector and what it stands for.
#[derive(Clone, Copy, Debug)]
struct SelectorContext {
    /// An index of `lists`. It also stands for the `SelectorListContext`.
    list: u32,
    /// The place of the selector in the list.
    index: u32,
}

/// The selectors that have the same first parts, by the next one. Upstream nests a
/// `SelectorMatcher` for this.
#[derive(Debug, Default)]
struct Step {
    /// `_elementMap` and `_elementPartialMap`.
    elements: Branches,
    /// `_classMap` and `_classPartialMap`.
    classes: Branches,
    /// `_attrValueMap` and `_attrValuePartialMap`.
    attributes: FxHashMap<String, Branches>,
}

/// The selectors that go on with a name or value of one kind.
#[derive(Debug, Default)]
struct Branches {
    by_name: FxHashMap<String, Branch>,
    /// The terminal selectors of the name `*`, which stands for any.
    star: Vec<u32>,
}

/// Where a name leads: indices of the `selectables` that end with it, and those that go on.
#[derive(Debug, Default)]
struct Branch {
    terminal: Vec<u32>,
    partial: Option<Box<Step>>,
}

impl Branches {
    fn add_terminal(&mut self, name: &str, selectable: u32) {
        self.by_name.entry(name.to_string()).or_default().terminal.push(selectable);
        if name == "*" {
            self.star.push(selectable);
        }
    }

    fn add_partial(&mut self, name: &str) -> &mut Step {
        self.by_name.entry(name.to_string()).or_default().partial.get_or_insert_default()
    }
}

impl<T> Default for SelectorMatcher<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SelectorMatcher<T> {
    /// A matcher without selectors.
    pub fn new() -> Self {
        Self { lists: Vec::new(), selectables: Vec::new(), root: Step::default() }
    }

    /// Add an object that can be found later on by calling `match_selector`.
    ///
    /// The selectors are the parts of one comma separated selector: a node that matches more than
    /// one of them gets the context once (`SelectorListContext`). Pass an `Arc` if the directive is
    /// in several scopes, to parse its selector only once: that takes longer than adding it.
    pub fn add_selectables(
        &mut self,
        css_selectors: impl Into<Arc<[CssSelector]>>,
        callback_context: T,
    ) {
        let css_selectors = css_selectors.into();
        let list = index(self.lists.len());
        for (i, selector) in css_selectors.iter().enumerate() {
            self.add_selectable(selector, SelectorContext { list, index: index(i) });
        }
        self.lists.push((css_selectors, callback_context));
    }

    fn add_selectable(&mut self, selector: &CssSelector, context: SelectorContext) {
        let CssSelector { element, class_names, attrs, not_selectors: _ } = selector;
        let id = index(self.selectables.len());
        self.selectables.push(context);
        let mut matcher = &mut self.root;

        if let Some(element) = element {
            if attrs.is_empty() && class_names.is_empty() {
                matcher.elements.add_terminal(element, id);
            } else {
                matcher = matcher.elements.add_partial(element);
            }
        }

        for (i, class_name) in class_names.iter().enumerate() {
            if attrs.is_empty() && i == class_names.len() - 1 {
                matcher.classes.add_terminal(class_name, id);
            } else {
                matcher = matcher.classes.add_partial(class_name);
            }
        }

        for (i, [name, value]) in pairs(attrs).iter().enumerate() {
            let values = matcher.attributes.entry(name.clone()).or_default();
            if i == attrs.len() / 2 - 1 {
                values.add_terminal(value, id);
                break;
            }
            matcher = values.add_partial(value);
        }
    }

    /// Find the objects that have been added via `add_selectables` whose css selector is contained
    /// in the given css selector (`match`). Returns whether there was one.
    ///
    /// Takes `&self`, so that one matcher can serve the templates of a scope on many threads. The
    /// `alreadyMatched` flags of upstream's `SelectorListContext`s are therefore state of the call.
    pub fn match_selector<'m>(
        &'m self,
        css_selector: &NodeSelector<'_>,
        matched_callback: impl FnMut(&'m CssSelector, &'m T),
    ) -> bool {
        let mut matching =
            Matching { matcher: self, css_selector, already_matched: Vec::new(), matched_callback };
        matching.match_step(&self.root)
    }
}

/// An index as the matcher stores it. The program would be out of memory before it overflows.
fn index(length: usize) -> u32 {
    u32::try_from(length).expect("more than u32::MAX selectors")
}

/// A call of [`SelectorMatcher::match_selector`].
struct Matching<'m, 'n, T, F> {
    matcher: &'m SelectorMatcher<T>,
    css_selector: &'n NodeSelector<'n>,
    /// The lists that have matched.
    already_matched: Vec<u32>,
    matched_callback: F,
}

impl<'m, T, F: FnMut(&'m CssSelector, &'m T)> Matching<'m, '_, T, F> {
    fn match_step(&mut self, step: &'m Step) -> bool {
        let NodeSelector { element, class_names, attrs } = self.css_selector;
        let mut result = false;

        if let Some(element) = element {
            let branch = step.elements.by_name.get(*element);
            result |= self.match_terminal(branch, &step.elements.star);
            result |= self.match_partial(branch);
        }

        for class_name in class_names {
            let branch = step.classes.by_name.get(&**class_name);
            result |= self.match_terminal(branch, &step.classes.star);
            result |= self.match_partial(branch);
        }

        for (name, value) in attrs {
            let Some(Branches { by_name, star }) = step.attributes.get(*name) else { continue };
            // The selectors without a value come first.
            let without_value = by_name.get("");
            let with_value =
                (!value.is_empty()).then(|| by_name.get(to_lower_case(value).as_ref()));
            result |= self.match_terminal(without_value, star);
            if let Some(branch) = with_value {
                result |= self.match_terminal(branch, star);
            }
            result |= self.match_partial(without_value);
            if let Some(branch) = with_value {
                result |= self.match_partial(branch);
            }
        }
        result
    }

    fn match_terminal(&mut self, branch: Option<&'m Branch>, star: &'m [u32]) -> bool {
        let mut result = false;
        for &selectable in branch.map_or(&[][..], |branch| &branch.terminal).iter().chain(star) {
            result |= self.finalize(selectable);
        }
        result
    }

    fn match_partial(&mut self, branch: Option<&'m Branch>) -> bool {
        branch.and_then(|branch| branch.partial.as_deref()).is_some_and(|step| {
            // The nested matcher looks at the whole selector again.
            self.match_step(step)
        })
    }

    /// `SelectorContext.finalize`.
    fn finalize(&mut self, selectable: u32) -> bool {
        let SelectorContext { list, index } = self.matcher.selectables[selectable as usize];
        let (selectors, context) = &self.matcher.lists[list as usize];
        let selector = &selectors[index as usize];
        // `listContext !== null`
        let is_in_list = selectors.len() > 1;
        if is_in_list && self.already_matched.contains(&list) {
            return true;
        }
        if selector.not_selectors.iter().any(|not| self.css_selector.contains(not)) {
            return false;
        }
        if is_in_list {
            self.already_matched.push(list);
        }
        (self.matched_callback)(selector, context);
        true
    }
}

/// Finds directives by the name of their class, for selectorless templates, and foreign
/// components by theirs.
#[derive(Clone, Debug, Default)]
pub struct SelectorlessMatcher<T> {
    registry: FxHashMap<String, Vec<T>>,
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
///
/// Upstream throws for names such as `[:foo]`. There is no need to handle that here, because a
/// template that has one cannot be bound: see
/// [`BindError::UnsupportedName`](crate::t2_binder::BindError::UnsupportedName).
pub fn create_css_selector_from_node<'t>(
    node: ElementOrTemplate<'t, '_>,
    changes: Changes,
) -> NodeSelector<'t> {
    let mut selector = NodeSelector::default();
    selector.assign(node, changes);
    selector
}
