//! What the project needs from its environment: the texts of files, and where an import leads.
//!
//! Owner of [`FileSystemHost`]: graph.

use std::borrow::Cow;
use std::path::Path;

use oxc_angular_compiler::TypesResolver;

/// Reads files and resolves module specifiers.
///
/// Paths are absolute, with `/` as separator, and as TypeScript would name the file: this is what
/// makes two imports the same file. All threads call it at the same time.
pub trait Host: Send + Sync {
    /// The text of a file; `None` if there is no such file. The project does not keep it.
    fn read(&self, path: &str) -> Option<Cow<'_, str>>;

    /// Whether there is a file. The project only asks for stylesheets, whose texts it does not need.
    fn exists(&self, path: &str) -> bool {
        self.read(path).is_some()
    }

    /// The file that the import of `specifier` in the file `from` leads to, as TypeScript resolves
    /// it for types: a source file, or the declaration file of a package.
    ///
    /// The project asks once for each specifier of a file, and only when it needs the answer.
    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String>;

    /// Files were added or removed: what was found out about the file system may be wrong now.
    ///
    /// The project then asks [`Self::resolve_module`] again.
    fn files_changed(&self) {}

    /// The file of a `templateUrl`. The Angular CLI and bundlers can map these.
    fn resolve_resource(&self, url: &str, from: &str) -> Option<String> {
        let mut parts: Vec<&str> = from.split('/').collect();
        parts.pop();
        let url = url.strip_prefix('/').map_or(url, |absolute| {
            parts = vec![""];
            absolute
        });
        for part in url.split('/') {
            match part {
                "." | "" => {}
                ".." => {
                    parts.pop();
                }
                name => parts.push(name),
            }
        }
        Some(parts.join("/"))
    }
}

/// The files on the disk, with the module resolution of a tsconfig.
#[derive(Debug)]
pub struct FileSystemHost {
    resolver: TypesResolver,
}

impl FileSystemHost {
    /// The files of the project of a tsconfig, whose `paths`, `baseUrl` and `customConditions` are
    /// used. If the tsconfig only references others, it is the one of these that has the first of
    /// the source files.
    pub fn new(tsconfig: Option<&str>, sources: &[String]) -> Self {
        let file = sources.first().map_or("", String::as_str);
        Self { resolver: TypesResolver::new(tsconfig.map(Path::new), Path::new(file)) }
    }
}

impl Host for FileSystemHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        std::fs::read_to_string(path).ok().map(Cow::Owned)
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).is_file()
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.resolver.resolve(specifier, from)
    }

    fn files_changed(&self) {
        self.resolver.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{FileSystemHost, Host};

    #[test]
    fn resolves_the_url_of_a_template() {
        let host = FileSystemHost::new(None, &[]);
        for (url, expected) in [
            ("a.html", "/src/app/a.html"),
            ("./a.html", "/src/app/a.html"),
            ("../shared/a.html", "/src/shared/a.html"),
            ("/a.html", "/a.html"),
        ] {
            let resolved = host.resolve_resource(url, "/src/app/a.component.ts");
            assert_eq!(resolved.as_deref(), Some(expected));
        }
    }
}
