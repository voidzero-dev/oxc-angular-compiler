//! Files on a disk that ignores the case of names, as most of those of Windows and macOS do. One file
//! can have several names there, in a program and for those who tell of changes.

use std::sync::Arc;
use std::time::SystemTime;

use oxc_angular_typecheck::driver::read_configuration;
use oxc_angular_typecheck::{NgProgram, Overlay};
use tsrs_vfs::iovfs::IoVFS;
use tsrs_vfs::vfstest::{MapFS, MapFile, from_map, symlink};
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::cases;
use crate::updates::{describe, expect_codes};

/// A disk in memory. Its files have the names that they were written with, and are found by all others
/// that only differ in their case.
struct Disk {
    files: IoVFS<MapFS>,
}

impl FS for Disk {
    fn use_case_sensitive_file_names(&self) -> bool {
        false
    }
    fn file_exists(&self, path: &str) -> bool {
        self.files.file_exists(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        self.files.read_file(path)
    }
    fn write_file(&self, path: &str, text: &str) -> Result<(), String> {
        self.files.write_file(path, text)
    }
    fn append_file(&self, path: &str, text: &str) -> Result<(), String> {
        self.files.append_file(path, text)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.files.remove(path)
    }
    fn chtimes(
        &self,
        path: &str,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> Result<(), String> {
        self.files.chtimes(path, accessed, modified)
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.files.directory_exists(path)
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.files.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.files.stat(path)
    }
    fn realpath(&self, path: &str) -> String {
        self.files.realpath(path)
    }
}

const TSCONFIG: &str = r#"{ "compilerOptions": { "strict": true, "skipLibCheck": true, "types": [], "lib": ["es2022"],
    "module": "es2022", "moduleResolution": "bundler", "experimentalDecorators": true },
    "include": ["src"], "angularCompilerOptions": { "strictTemplates": true } }"#;

/// `@angular/core`, as the tests of `oxc_angular_project` have it.
const CORE: [(&str, &str); 3] = [
    (
        "node_modules/@angular/core/package.json",
        include_str!(
            "../../oxc_angular_project/tests/fixtures/packages/@angular/core/package.json"
        ),
    ),
    (
        "node_modules/@angular/core/types/core.d.ts",
        include_str!(
            "../../oxc_angular_project/tests/fixtures/packages/@angular/core/types/core.d.ts"
        ),
    ),
    (
        "node_modules/@angular/core/types/_signals-chunk.d.ts",
        include_str!(
            "../../oxc_angular_project/tests/fixtures/packages/@angular/core/types/_signals-chunk.d.ts"
        ),
    ),
];

const USER: &str = "import { Component, input } from '@angular/core';
@Component({ selector: 'app-user', template: '<b>{{ name() }}</b>' })
export class User { readonly name = input.required<string>(); }
";

/// Something with a template that has a `User`, whose name is a number here.
fn main_with(from: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';
import {{ User }} from '{from}';
@Component({{ selector: 'app-main', imports: [User], template: '<app-user [name]=\"1\" />' }})
export class Main {{}}
"
    )
}

/// A project on such a disk.
struct Project {
    disk: &'static Disk,
    overlay: Arc<Overlay>,
    /// The name of its directory, which can be another one than that of the disk.
    directory: String,
}

impl Project {
    /// Files by their paths, and links by those with the directories that they lead to. Without a
    /// root, they are in the directory.
    fn new(directory: &str, files: &[(&str, &str)], links: &[(&str, &str)]) -> Self {
        let place = |name: &str| match name.contains(":/") || name.starts_with('/') {
            true => name.to_string(),
            false => format!("{directory}/{name}"),
        };
        let mut all: Vec<(String, MapFile)> = Vec::new();
        for (name, text) in CORE.iter().chain(files) {
            all.push((place(name), (*text).into()));
        }
        all.extend(links.iter().map(|(name, to)| (place(name), symlink(&place(to)))));
        let disk = Disk { files: from_map(all, false) };
        // The checkers keep the file system of an overlay for as long as there are any.
        let disk: &Disk = Box::leak(Box::new(disk));
        let overlay = Overlay::on(disk);
        Self { disk, overlay, directory: directory.to_string() }
    }

    fn open(&self) -> NgProgram {
        open(&self.directory, &self.overlay)
    }

    /// The program of the project by another name of its directory.
    fn open_by(&self, directory: &str) -> NgProgram {
        open(directory, &Overlay::on(self.disk))
    }
}

fn open(project: &str, overlay: &Arc<Overlay>) -> NgProgram {
    let config = read_configuration(project, "/", overlay);
    assert!(config.errors.is_empty(), "{:?}", config.errors);
    NgProgram::open(config, overlay, cases::one_checker())
}

/// A shell on Windows can start in `c:\`, but the real path of a linked package has `C:/`.
#[test]
fn checks_linked_packages_from_a_directory_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main_with("lib").replace("User", "UserModule")),
        ("libs/lib/package.json", r#"{ "name": "lib", "types": "index.ts" }"#),
        ("libs/lib/index.ts", "export { UserModule } from './user.module';\n"),
        ("libs/lib/user.ts", USER),
        (
            "libs/lib/user.module.ts",
            "import { NgModule } from '@angular/core';
import { User } from './user';
@NgModule({ imports: [User], exports: [User] })
export class UserModule {}
",
        ),
    ];
    let links = [("node_modules/lib", "libs/lib")];
    let project = Project::new("C:/Work/App", &files, &links);
    let expected = describe(&project.open());
    expect_codes(&expected, &["TS2322"], &["TS1149"]);
    let found = describe(&project.open_by("c:/Work/App"));
    assert_eq!(found.replace("c:/", "C:/"), expected);
    // TypeScript has two names for `@angular/core` then, and says so.
    for directory in ["C:/work/app", "c:/work/App"] {
        let found = describe(&project.open_by(directory));
        expect_codes(&found, &["TS2322", "TS1149"], &["TS2307"]);
    }
}

/// `rootDirs` are compared as TypeScript compares paths.
#[test]
fn finds_files_in_root_directories_in_another_case() {
    let options = r#""rootDirs": ["Src", "generated"], "strict": true"#;
    let tsconfig = TSCONFIG.replace(r#""strict": true"#, options);
    let main = main_with("./user");
    let files = [("tsconfig.json", &*tsconfig), ("src/user.ts", USER), ("src/main.ts", &main)];
    let found = describe(&Project::new("/Users/me/App", &files, &[]).open());
    expect_codes(&found, &["TS2322"], &["NG3004", "TS1149"]);
}
