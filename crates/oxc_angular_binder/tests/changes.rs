//! The compiler and the type checker have to agree about what a version of Angular does.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::component::Prerelease;

type Method = fn(&AngularVersion) -> bool;

/// What both know of a version, each from a list of its own.
const SHARED: [(Change, Method); 5] = [
    (Change::AriaPropertyBindings, AngularVersion::supports_aria_property),
    (Change::DeferredImportsByBlock, AngularVersion::supports_named_deferred_imports),
    (Change::EventPropertyErrors, AngularVersion::rejects_template_event_attribute_bindings),
    (Change::ParenthesizedExpressions, AngularVersion::keeps_parenthesized_expressions),
    (Change::RejectsMixedAnimations, AngularVersion::rejects_mixed_animations),
];

/// Versions on both sides of all that is the first one with a change.
fn versions() -> impl Iterator<Item = AngularVersion> {
    let prereleases = (0..16).flat_map(|n| [Prerelease::Next(n), Prerelease::Rc(n)]);
    let suffixes: Vec<_> = prereleases.map(Some).chain([None]).collect();
    let minors = (19..=23).flat_map(|major| (0..=4).map(move |minor| (major, minor)));
    minors.flat_map(move |(major, minor)| {
        let first = suffixes.clone().into_iter().map(move |prerelease| (0, prerelease));
        let patches = first.chain((1..40).map(|patch| (patch, None)));
        patches.map(move |(patch, prerelease)| AngularVersion { major, minor, patch, prerelease })
    })
}

#[test]
fn the_compiler_agrees() {
    for version in versions() {
        let changes = Changes::of(Some(version));
        for (change, compiler) in SHARED {
            assert_eq!(changes.has(change), compiler(&version), "{change:?} in {version:?}");
        }
    }
}

#[test]
fn a_change_starts_with_its_first_release() {
    let all: Vec<AngularVersion> = versions().collect();
    for change in Change::ALL {
        for first in change.since() {
            let place = all.iter().position(|version| version == first);
            let place = place.unwrap_or_else(|| panic!("{change:?} is since {first:?}"));
            assert!(Changes::of(Some(all[place])).has(*change), "{change:?} in {first:?}");
        }
    }
}
