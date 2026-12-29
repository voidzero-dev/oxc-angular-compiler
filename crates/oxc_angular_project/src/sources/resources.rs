//! The files that a component names, and which of them are not there.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`,
//! `src/ngtsc/annotations/component/src/{handler,resources}.ts` (`makeResourceNotFoundError`) and
//! `src/ngtsc/resource/src/loader.ts` (`fallbackResolve`). The record of a file does not know them:
//! they can be added without a change to it.

use crate::diagnostics::Diagnostic;
use crate::host::Host;
use crate::ids::ClassId;
use crate::options::Options;
use crate::project::Project;
use crate::record::{Place, StyleSource, TemplateSource};

const COMPONENT_RESOURCE_NOT_FOUND: u32 = 2008;

/// The file that a URL in the file `from` means: the first that is there of those that it can be,
/// or the first of all.
///
/// Upstream lets TypeScript look for a module of this name that cannot be there, and takes the
/// places where it has looked.
pub fn resolve_resource(url: &str, from: &str, options: &Options, host: &dyn Host) -> String {
    let mut candidates = Vec::new();
    if url.starts_with('/') {
        candidates.extend(options.resource_dirs.iter().map(|directory| join(directory, url)));
    } else {
        let directory = from.rsplit_once('/').map_or("", |(directory, _)| directory);
        candidates.push(join(directory, url));
        // `tryLoadModuleUsingRootDirs`
        let own = &candidates[0];
        let directories = options.root_dirs.iter().map(|directory| directory.trim_end_matches('/'));
        let suffix_in =
            |directory: &str| own.strip_prefix(directory).filter(|suffix| suffix.starts_with('/'));
        let of_own = directories.clone().filter(|directory| suffix_in(directory).is_some());
        if let Some(of_own) = of_own.max_by_key(|directory| directory.len()) {
            let suffix = suffix_in(of_own).unwrap_or_default();
            let others = directories.filter(|directory| *directory != of_own);
            let others = others.map(|directory| format!("{directory}{suffix}"));
            let others = others.collect::<Vec<_>>();
            candidates.extend(others);
        }
    }
    let style = |path: &str| {
        let mut styles = [".scss", ".sass", ".less", ".styl"].into_iter();
        let stem = styles.find_map(|extension| path.strip_suffix(extension))?;
        // It may have been compiled before.
        Some(format!("{stem}.css"))
    };
    if let [only] = &mut candidates[..]
        && style(only).is_none()
    {
        return std::mem::take(only);
    }
    for candidate in &candidates {
        if host.exists(candidate) {
            return candidate.clone();
        }
        if let Some(compiled) = style(candidate).filter(|compiled| host.exists(compiled)) {
            return compiled;
        }
    }
    candidates.into_iter().next().unwrap_or_else(|| url.to_owned())
}

/// The path of a file relative to a directory.
fn join(directory: &str, relative: &str) -> String {
    let mut parts: Vec<&str> = directory.trim_end_matches('/').split('/').collect();
    for part in relative.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            name => parts.push(name),
        }
    }
    parts.join("/")
}

/// What the error says of a style that a template links.
const LINKED: &str = " linked from the template";

/// Whether a component has a `templateUrl` without a file. It has an empty template then, and is
/// poisoned.
pub fn is_template_missing(project: &Project, class: ClassId) -> bool {
    let directive = project.class(class).directive.as_deref();
    let component = directive.and_then(|directive| directive.component.as_deref());
    component.is_some_and(|component| {
        matches!(component.template.0, Some(TemplateSource::External { .. }))
            && project.template_file(class).is_none_or(|file| project.template(file).is_none())
    })
}

/// The files that a component names, whether or not they are there: its template, and then its
/// styles.
pub fn resources(project: &Project, class: ClassId) -> Vec<String> {
    let Some(directive) = project.class(class).directive.as_deref() else { return Vec::new() };
    if directive.component.is_none() {
        return Vec::new();
    }
    let template = project.template_file(class);
    let linked = template.and_then(|file| project.template(file));
    let linked = linked.into_iter().flat_map(|template| &template.style_urls);
    let own = directive.styles.0.iter().filter_map(|style| match style {
        StyleSource::External { url, .. } | StyleSource::Linked { url, .. } => Some(url),
        _ => None,
    });
    let styles = own.chain(linked).map(|url| project.resource(class.file, url));
    template.map(|file| project.path(file).to_owned()).into_iter().chain(styles).collect()
}

/// The errors for the files of a component that are not there: its template, and then its styles.
pub fn missing_resources(project: &Project, class: ClassId) -> Vec<Diagnostic> {
    let Some(directive) = project.class(class).directive.as_deref() else { return Vec::new() };
    let Some(component) = directive.component.as_deref() else { return Vec::new() };
    let error = |kind, url: &str, end, place: Place| Diagnostic {
        code: COMPONENT_RESOURCE_NOT_FOUND,
        is_warning: false,
        file: class.file,
        range: place.0,
        message: format!("Could not find {kind} file '{url}'{end}."),
        related: Vec::new(),
    };
    let mut errors = Vec::new();
    if let Some(TemplateSource::External { url, place }) = &component.template.0
        && is_template_missing(project, class)
    {
        errors.push(error("template", url, "", *place));
    }
    let is_missing = |url: &str| !project.host().exists(&project.resource(class.file, url));
    for style in &directive.styles.0 {
        let (url, place, end) = match style {
            StyleSource::External { url, place } => (url, place, ""),
            StyleSource::Linked { url, place } => (url, place, LINKED),
            _ => continue,
        };
        if is_missing(url) {
            errors.push(error("stylesheet", url, end, *place));
        }
    }
    if let Some(TemplateSource::External { place, .. }) = &component.template.0 {
        let template = project.template_file(class).and_then(|file| project.template(file));
        for url in template.into_iter().flat_map(|template| &template.style_urls) {
            if is_missing(url) {
                errors.push(error("stylesheet", url, LINKED, *place));
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::resolve_resource;
    use crate::host::Host;
    use crate::options::Options;

    struct Files(&'static [&'static str]);

    impl Host for Files {
        fn read(&self, path: &str) -> Option<Cow<'_, str>> {
            self.0.contains(&path).then_some(Cow::Borrowed(""))
        }

        fn resolve_module(&self, _: &str, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn finds_the_file_of_a_url() {
        let files = Files(&["/gen/app/b.html", "/gen/c.html", "/src/app/d.css", "/src/app/e.scss"]);
        let options = Options {
            root_dirs: vec!["/src".to_owned(), "/gen/".to_owned()],
            resource_dirs: vec!["/src".to_owned(), "/gen/".to_owned()],
            ..Options::default()
        };
        for (url, expected) in [
            ("a.html", "/src/app/a.html"),
            ("./a.html", "/src/app/a.html"),
            ("../shared/a.html", "/src/shared/a.html"),
            ("/a.html", "/src/a.html"),
            ("./b.html", "/gen/app/b.html"),
            ("/c.html", "/gen/c.html"),
            ("d.scss", "/src/app/d.css"),
            ("e.scss", "/src/app/e.scss"),
            ("f.scss", "/src/app/f.scss"),
        ] {
            let found = resolve_resource(url, "/src/app/a.component.ts", &options, &files);
            assert_eq!(found, expected);
        }
    }
}
