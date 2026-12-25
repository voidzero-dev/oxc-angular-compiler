//! What the project needs from its environment: the texts of files, and where an import leads.
//!
//! Owner of [`FileSystemHost`]: graph.

use std::borrow::Cow;
use std::path::Path;

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::TypesResolver;

/// Where a declaration file declares a value for all files, such as `Math`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalValue {
    /// The file.
    pub path: String,
    /// The declaration.
    pub declaration: SourceRange,
    /// Its name.
    pub name: SourceRange,
}

/// Reads files and resolves module specifiers.
///
/// Paths are absolute, with `/` as separator, and as TypeScript would name the file: this is what
/// makes two imports the same file. All threads call it at the same time.
pub trait Host: Send + Sync {
    /// The text of a file; `None` if there is no such file. The project does not keep it.
    fn read(&self, path: &str) -> Option<Cow<'_, str>>;

    /// Whether there is a file that can be read. The project only asks for stylesheets, whose texts it
    /// does not need.
    fn exists(&self, path: &str) -> bool {
        self.read(path).is_some()
    }

    /// The file that the import of `specifier` in the file `from` leads to, as TypeScript resolves
    /// it for types: a source file, or the declaration file of a package. It has to be a file of the
    /// program, which a JavaScript file is only with `allowJs`.
    ///
    /// The project asks once for each specifier of a file, and only when it needs the answer.
    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String>;

    /// Files were added or removed: what was found out about the file system may be wrong now.
    ///
    /// The project then asks [`Self::resolve_module`] again.
    fn files_changed(&self) {}

    /// The file of a `templateUrl` or a style of the file `from`, for a host that maps these
    /// itself, as bundlers can (`resourceNameToFileName`). `None` to look where Angular does.
    fn resolve_resource(&self, _url: &str, _from: &str) -> Option<String> {
        None
    }

    /// The first declaration of a global value. Only an error asks for it, to say why the value is
    /// not known. `None` if there is no such value, or if the host does not know them.
    fn global(&self, _name: &str) -> Option<GlobalValue> {
        None
    }
}

/// The files on the disk, with the module resolution of a tsconfig. It does not know which
/// JavaScript files are in the program.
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

/// A path of the file system as TypeScript writes it. On Windows: with `/` as separator, and without
/// the `\\?\` that `canonicalize` begins it with.
pub fn typescript_path(path: &str) -> Cow<'_, str> {
    if !cfg!(windows) {
        return Cow::Borrowed(path);
    }
    let path = path.replace('\\', "/");
    Cow::Owned(match path.strip_prefix("//?/") {
        Some(verbatim) => match verbatim.strip_prefix("UNC/") {
            Some(share) => format!("//{share}"),
            None => verbatim.to_owned(),
        },
        None => path,
    })
}

impl Host for FileSystemHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        std::fs::read_to_string(path).ok().map(Cow::Owned)
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).is_file()
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        let path = self.resolver.resolve(specifier, from)?;
        Some(typescript_path(&path).into_owned())
    }

    fn files_changed(&self) {
        self.resolver.clear();
    }
}
