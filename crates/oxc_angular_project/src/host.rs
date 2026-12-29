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
    /// Whether it is a namespace, such as `Intl`.
    pub is_namespace: bool,
}

/// A name that files declare for all others, see [`Host::global_name`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalName {
    /// What declares its value: of more than one declaration the one that TypeScript takes
    /// (`valueDeclaration`). If it is only a type, the first one.
    pub declaration: GlobalDeclaration,
    /// Where a namespace of the name is declared, but for the libraries of TypeScript.
    pub namespaces: Vec<DeclaringFile>,
}

/// What declares a global name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GlobalDeclaration {
    /// The host does not know it.
    #[default]
    Unknown,
    /// Nothing does.
    Nowhere,
    /// A library of TypeScript. The project does not read these.
    Library,
    /// A file.
    File(DeclaringFile),
    /// The `export as namespace` of a file, which is all of it.
    Module {
        /// The file.
        path: String,
    },
}

/// A file with a global declaration at its top level or in a `declare global`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaringFile {
    /// The file.
    pub path: String,
    /// The place of the `declare global` in the file, see [`AmbientModule::block`].
    pub block: Option<u32>,
}

/// A `declare module 'name'`, see [`Host::ambient_modules`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmbientModule {
    /// The name. It can have a `*` for any text.
    pub name: String,
    /// The file that declares it.
    pub path: String,
    /// Its place among the `declare module 'name'` and `declare global` of the file, in the order of
    /// the text. One in another comes after that.
    pub block: u32,
    /// Whether it adds something to a module that is there: in a file that is a module itself.
    pub is_augmentation: bool,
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

    /// Whether names that only differ in their case are different files, as TypeScript sees it
    /// (`useCaseSensitiveFileNames`). A file still has one name for the project, which is the one that
    /// all other functions give it.
    fn is_case_sensitive(&self) -> bool {
        true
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

    /// The declaration of a global value in a library of TypeScript. Only an error asks for it, to say
    /// why the value is not known. `None` if there is no such value, or if the host does not know them.
    fn global(&self, _name: &str) -> Option<GlobalValue> {
        None
    }

    /// What declares a global name.
    ///
    /// The project only asks for a name that a decorator needs, once, and again in each update.
    fn global_name(&self, _name: &str) -> GlobalName {
        GlobalName::default()
    }

    /// All `declare module 'name'` of the files, in the order of the program.
    ///
    /// The project asks once, and again in each update.
    fn ambient_modules(&self) -> Vec<AmbientModule> {
        Vec::new()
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

/// The path from a directory to something in it, with a slash at its beginning. If the case of names
/// does not count, it is compared letter by letter, and most paths differ early.
pub fn path_in<'a>(directory: &str, path: &'a str, is_case_sensitive: bool) -> Option<&'a str> {
    let directory = directory.trim_end_matches('/');
    let rest = path.strip_prefix(directory).or_else(|| {
        let mut rest = path.chars();
        let is_next = |expected: char| {
            let next = rest.next();
            next.is_some_and(|next| {
                next == expected || next.to_lowercase().eq(expected.to_lowercase())
            })
        };
        let is_same = !is_case_sensitive && directory.chars().all(is_next);
        is_same.then_some(rest.as_str())
    });
    rest.filter(|rest| rest.starts_with('/'))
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

    fn is_case_sensitive(&self) -> bool {
        // By default the case counts on no disk of these.
        !cfg!(any(windows, target_os = "macos"))
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        let path = self.resolver.resolve(specifier, from)?;
        Some(typescript_path(&path).into_owned())
    }

    fn files_changed(&self) {
        self.resolver.clear();
    }
}
