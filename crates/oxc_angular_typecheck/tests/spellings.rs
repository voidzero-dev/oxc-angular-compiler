//! Files on a disk that ignores the case of names, as most of those of Windows and macOS do. One file
//! can have several names there, in a program and for those who tell of changes.

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use oxc_angular_typecheck::driver::{DriverOptions, read_configuration};
use oxc_angular_typecheck::{Changes, NgProgram, Overlay};
use tsrs_vfs::iovfs::IoVFS;
use tsrs_vfs::vfstest::{MapFS, MapFile, from_map, symlink};
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::cases;
use crate::updates::{describe, diff, expect_codes, without_files};

/// A disk in memory. Its files have the names that they were written with, and are found by all others
/// that only differ in their case.
struct Disk {
    files: IoVFS<MapFS>,
    system: System,
    /// The paths of all files that were read.
    read: Mutex<Vec<String>>,
}

/// What the real path of a file is like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    /// It has the names that the directories have for it.
    Windows,
    /// It only differs from a path that has a link in it.
    MacOs,
}

const SYSTEMS: [System; 2] = [System::Windows, System::MacOs];

impl FS for Disk {
    fn use_case_sensitive_file_names(&self) -> bool {
        false
    }
    fn file_exists(&self, path: &str) -> bool {
        self.files.file_exists(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        self.read.lock().unwrap().push(path.to_string());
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
        if self.system == System::Windows || self.files.stat(path).is_none() {
            return self.files.realpath(path);
        }
        let mut real_path = String::new();
        for name in path.split('/').skip(1) {
            real_path = format!("{real_path}/{name}");
            if let Some(target) = self.files.fsys().get_target_of_symlink(&real_path) {
                real_path = self.realpath(&target);
            }
        }
        real_path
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

/// A project on such a disk, whose program is compared with a new one after each change.
struct Project {
    disk: &'static Disk,
    overlay: Arc<Overlay>,
    /// The name of its directory, which can be another one than that of the disk.
    directory: String,
    program: Option<NgProgram>,
}

impl Project {
    /// Files, and links with the directories that they lead to.
    fn new(system: System, files: &[(&str, &str)], links: &[(&str, &str)]) -> Self {
        let directory = match system {
            System::Windows => "C:/Work/App",
            System::MacOs => "/Users/me/App",
        };
        let place = |name: &str| format!("{directory}/{name}");
        let mut all: Vec<(String, MapFile)> = Vec::new();
        for (name, text) in CORE.iter().chain(files) {
            all.push((place(name), (*text).into()));
        }
        all.extend(links.iter().map(|(name, to)| (place(name), symlink(&place(to)))));
        let disk = Disk { files: from_map(all, false), system, read: Mutex::default() };
        // The checkers keep the file system of an overlay for as long as there are any.
        let disk: &Disk = Box::leak(Box::new(disk));
        let overlay = Overlay::on(disk);
        Self { disk, overlay, directory: directory.to_string(), program: None }
    }

    fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.directory)
    }

    /// The path of a file or a directory as the disk has it, or would have if it was there.
    fn place(&self, path: &str) -> String {
        let files = &self.disk.files;
        if files.stat(path).is_some() {
            return files.realpath(path);
        }
        let (directory, name) = path.rsplit_once('/').unwrap();
        format!("{}/{name}", self.place(directory))
    }

    fn write(&self, name: &str, text: &str) {
        self.disk.files.write_file(&self.place(&self.path(name)), text).unwrap();
    }

    fn remove(&self, name: &str) {
        self.disk.files.remove(&self.path(name)).unwrap();
    }

    /// Gives a file or a directory another name.
    fn rename(&self, from: &str, to: &str) {
        let from = self.place(&self.path(from));
        let files = &self.disk.files;
        let known = files.fsys().entries();
        files.remove(&from).unwrap();
        let to = self.place(&self.path(to));
        for (path, file) in known {
            let rest = path.strip_prefix(&from).filter(|it| it.is_empty() || it.starts_with('/'));
            if let Some(rest) = rest.filter(|_| file.mode.is_regular()) {
                let text = String::from_utf8(file.data).unwrap();
                files.write_file(&format!("{to}{rest}"), &text).unwrap();
            }
        }
    }

    fn open(&self) -> NgProgram {
        open(&self.directory, &self.overlay)
    }

    /// All that is reported after the changes, which has to be what a new program reports.
    fn compare(&mut self, step: &str, changes: &Changes) -> String {
        let program = self.program.take().unwrap_or_else(|| self.open()).update(changes);
        let actual = describe(&program);
        self.program = Some(program);
        let expected = describe(&self.open());
        assert!(
            actual == expected,
            "{step}, {:?} (- new, + updated)\n{}",
            self.disk.system,
            diff(&expected, &actual)
        );
        without_files(actual)
    }

    /// Tells the program of files that have changed.
    fn follow(&mut self, step: &str, files: &[&str]) -> String {
        let files = files.iter().map(|name| self.path(name)).collect();
        self.compare(step, &Changes { files, ..Changes::default() })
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

/// Whoever reads `angular.json` can have the names that the disk has for the files, and the program
/// others. That does not give a file two names in the program.
#[test]
fn replaces_files_by_their_names_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", "import { env } from './env';\nexport const main: string = env;\n"),
        ("src/env.ts", "export const env = 'dev';\n"),
        ("src/env.prod.ts", "export const env = 1;\n"),
    ];
    for system in SYSTEMS {
        let project = Project::new(system, &files, &[]);
        let directory = project.directory.to_lowercase();
        let config = read_configuration(&directory, "/", &project.overlay);
        let options = DriverOptions {
            file_replacements: vec![(project.path("src/env.ts"), project.path("src/env.prod.ts"))],
            ..cases::one_checker()
        };
        let program = NgProgram::open(config, &project.overlay, options);
        let found = describe(&program);
        expect_codes(&found, &["TS2322"], &["TS1149", "TS1261", "TS2307"]);
        let names = ["src/env.prod.ts", "src/env.ts", "src/main.ts", "tsconfig.json"];
        let mut used = program.used_files();
        used.sort_unstable();
        assert_eq!(used, names.map(|name| format!("{directory}/{name}")));
    }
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
    let project = Project::new(System::Windows, &files, &links);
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
    let found = describe(&Project::new(System::MacOs, &files, &[]).open());
    expect_codes(&found, &["TS2322"], &["NG3004", "TS1149"]);
}

/// The type-check file of a source has another name than before if that has.
#[test]
fn keeps_the_type_check_file_of_a_renamed_file() {
    let wrong = USER.replace("name()", "missing");
    let main = main_with("./user");
    let files = [("tsconfig.json", TSCONFIG), ("src/user.ts", &*wrong), ("src/main.ts", &main)];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        expect_codes(&project.follow("nothing", &[]), &["TS2339"], &[]);
        project.rename("src/user.ts", "src/User.ts");
        project.write("src/main.ts", &main_with("./User"));
        // With a new file, the program looks at the names of all files again.
        project.write("src/more.ts", "export {};\n");
        let changed = ["src/user.ts", "src/User.ts", "src/main.ts", "src/more.ts"];
        let found = project.follow("another name", &changed);
        expect_codes(&found, &["TS2339", "User.ngtypecheck.ts"], &["TS6053", "TS1261"]);
    }
}

/// A file is one for the project too if `include` and the link of its package lead to it by two names.
#[test]
fn knows_a_file_with_two_names_once() {
    let tsconfig = TSCONFIG.replace(r#"["src"]"#, r#"["libs", "src"]"#);
    let main = main_with("lib");
    let files = [
        ("tsconfig.json", &*tsconfig),
        ("src/main.ts", &main),
        ("libs/lib/package.json", r#"{ "name": "lib", "types": "index.ts" }"#),
        ("libs/lib/index.ts", "export * from './user';\n"),
        ("libs/lib/user.ts", USER),
        ("libs/lib/other.ts", &USER.replace("User", "Other").replace("app-user", "app-other")),
    ];
    let mut project = Project::new(System::Windows, &files, &[("node_modules/lib", "libs/lib")]);
    project.directory = "c:/Work/App".to_string();
    expect_codes(&project.follow("nothing", &[]), &["TS2322"], &["TS1149"]);
    project.write("libs/lib/index.ts", "export * from './user';\nexport * from './other';\n");
    project.write("src/main.ts", &main.replace("User", "Other").replace("app-user", "app-other"));
    let found = project.follow("another export", &["libs/lib/index.ts", "src/main.ts"]);
    expect_codes(&found, &["TS2322"], &["NG1010", "TS2305"]);
}

/// TypeScript can be told that it does no harm to write the name of a file in another case.
#[test]
fn follows_an_import_in_another_case() {
    let options = r#""forceConsistentCasingInFileNames": false, "strict": true"#;
    let tsconfig = TSCONFIG.replace(r#""strict": true"#, options);
    let user = |input: &str| {
        format!(
            "import {{ Component, input }} from '@angular/core';
@Component({{ selector: 'app-user', standalone: false, template: '<app-user />' }})
export class User {{ readonly {input} = input<string>(); }}
"
        )
    };
    let main = main_with("./module").replace("User", "UserModule");
    // `include` or the import can be the first one that names the file.
    for (name, import) in [("a-user", "A-user"), ("z-user", "Z-user")] {
        let file = format!("src/{name}.ts");
        let module = format!(
            "import {{ NgModule }} from '@angular/core';
import {{ User }} from './{import}';
@NgModule({{ declarations: [User], exports: [User] }})
export class UserModule {{}}
"
        );
        let files = [
            ("tsconfig.json", &*tsconfig),
            ("src/main.ts", &main),
            ("src/module.ts", &module),
            (&file, &user("name")),
        ];
        for system in SYSTEMS {
            let mut project = Project::new(system, &files, &[]);
            expect_codes(&project.follow("nothing", &[]), &["TS2322"], &["TS1261", "NG8001"]);
            project.write(&file, &user("title"));
            let found = project.follow("another input", &[&file]);
            expect_codes(&found, &["NG8002"], &["TS2322", "NG8001"]);
        }
    }
}

/// Each component that has the template is checked with it, whatever case it writes the name in.
#[test]
fn follows_a_template_with_two_names() {
    let class = |name: &str, url: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app-{name}', templateUrl: '{url}' }})
export class Main {{ readonly name = ''; }}
"
        )
    };
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/a.ts", &class("a", "./main.html")),
        ("src/b.ts", &class("b", "./Main.html")),
        ("src/c.ts", &class("c", "../SRC/main.HTML")),
        ("src/main.html", "{{ name }}"),
    ];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        expect_codes(&project.follow("nothing", &[]), &[], &["TS2339", "NG2008"]);
        for changed in ["src/main.html", "src/Main.html", "SRC/MAIN.html"] {
            for (text, count) in [("{{ missing }}", 3), ("{{ name }}", 0)] {
                project.write("src/main.html", text);
                let found = project.follow(changed, &[changed]);
                assert_eq!(found.matches("TS2339").count(), count, "{found}");
            }
        }
        project.remove("src/main.html");
        let found = project.follow("no template", &["src/main.html"]);
        assert_eq!(found.matches("NG2008").count(), 3, "{found}");
        project.write("src/main.html", "{{ missing }}");
        let found = project.follow("a template", &["src/main.html"]);
        assert_eq!(found.matches("TS2339").count(), 3, "{found}");
    }
}

/// The `package.json` of a linked package is asked for by the path of the link, and told of by its own.
#[test]
fn follows_the_manifest_of_a_linked_package() {
    let main = main_with("lib");
    let manifest = |types: &str| format!(r#"{{ "name": "lib", "types": "{types}" }}"#);
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main),
        ("libs/lib/package.json", &manifest("missing.ts")),
        ("libs/lib/user.ts", USER),
    ];
    for system in SYSTEMS {
        // On macOS the text of a link can be in another case, too.
        for to in ["libs/lib", "Libs/LIB"] {
            let mut project = Project::new(system, &files, &[("node_modules/lib", to)]);
            expect_codes(&project.follow("nothing", &[]), &["TS2307"], &["TS2322"]);
            project.write("libs/lib/package.json", &manifest("user.ts"));
            let found = project.follow("its types", &["libs/lib/package.json"]);
            expect_codes(&found, &["TS2322"], &["TS2307"]);
            // As a listing can have it.
            project.write("libs/lib/package.json", &manifest("missing.ts"));
            let found = project.follow("a file that is missing", &["libs/lib/Package.json"]);
            expect_codes(&found, &["TS2307"], &["TS2322"]);
        }
    }
}

/// The text of a link can write a directory in another case, and macOS takes it for the real path.
#[test]
fn follows_files_behind_a_link_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main_with("./shared/user")),
        ("libs/shared/user.ts", USER),
    ];
    for system in SYSTEMS {
        let links = [("src/shared", "Libs/Shared"), ("again", "Libs/shared")];
        let mut project = Project::new(system, &files, &links);
        expect_codes(&project.follow("nothing", &[]), &["TS2322"], &["TS2339"]);
        project.write("libs/shared/user.ts", &USER.replace("name()", "missing"));
        let found = project.follow("a file", &["libs/shared/user.ts"]);
        expect_codes(&found, &["TS2339"], &[]);
        project.write("libs/shared/user.ts", USER);
        expect_codes(&project.follow("its directory", &["libs/shared"]), &["TS2322"], &["TS2339"]);
        project.write("libs/shared/user.ts", &USER.replace("name()", "missing"));
        expect_codes(&project.follow("another link to it", &["again"]), &["TS2339"], &[]);
    }
}

/// A directory stands for all files in it, whatever case it is written in.
#[test]
fn follows_directories_by_their_names_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main_with("./shared/user")),
        ("src/shared/user.ts", USER),
        ("src/shared/more.ts", "export {};\n"),
    ];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        expect_codes(&project.follow("nothing", &[]), &["TS2322"], &["TS2339"]);
        project.write("src/shared/user.ts", &USER.replace("name()", "missing"));
        let found = project.follow("a file in it", &["src/Shared"]);
        expect_codes(&found, &["TS2339"], &[]);
        project.remove("src/shared");
        let found = project.follow("no directory", &["SRC/Shared"]);
        expect_codes(&found, &["TS2307"], &["TS6053", "TS2339"]);
    }
}

/// The first rename does what TypeScript says about the import, and the second one breaks it again.
#[test]
fn follows_a_file_that_is_renamed_in_another_case() {
    let main = main_with("./User");
    let files = [("tsconfig.json", TSCONFIG), ("src/user.ts", USER), ("src/main.ts", &main)];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        expect_codes(&project.follow("nothing", &[]), &["TS1261", "TS2322"], &[]);
        let names = ["src/user.ts", "src/User.ts"];
        project.rename(names[0], names[1]);
        expect_codes(&project.follow("the right name", &names), &["TS2322"], &["TS1261"]);
        project.write("src/more.ts", "export const more: string = 1;\n");
        let found = project.follow("another file", &["src/more.ts"]);
        assert_eq!(found.matches("TS2322").count(), 2, "{found}");
        expect_codes(&found, &[], &["TS6053"]);
        project.rename(names[1], names[0]);
        expect_codes(&project.follow("the wrong name", &names), &["TS1261", "TS2322"], &[]);
        // The name and the import at the same time.
        project.rename(names[0], names[1]);
        project.write("src/main.ts", &main_with("./user"));
        let changed = [names[0], names[1], "src/main.ts"];
        expect_codes(&project.follow("both names", &changed), &["TS1149", "TS2322"], &["TS6053"]);
        project.rename(names[1], names[0]);
        // Whoever tells of it does not know how it is written.
        let found = project.follow("by one name", &["SRC/USER.ts"]);
        expect_codes(&found, &["TS2322"], &["TS1149", "TS6053"]);
        // A name that it had before, with another text.
        project.rename(names[0], names[1]);
        project.write(names[1], &USER.replace("name()", "missing"));
        let found = project.follow("a name and a text", &names);
        expect_codes(&found, &["TS1149", "TS2322", "TS2339"], &[]);
        project.write(names[1], USER);
        expect_codes(&project.follow("a text", &[names[1]]), &["TS2322"], &["TS2339"]);
        project.rename(names[1], names[0]);
        expect_codes(&project.follow("a name", &names), &["TS2322"], &["TS2339", "TS1149"]);
    }
}

/// The same for a directory, of which all files have other names.
#[test]
fn follows_a_directory_that_is_renamed_in_another_case() {
    let main = main_with("./shared/user");
    let files = [("tsconfig.json", TSCONFIG), ("src/shared/user.ts", USER), ("src/main.ts", &main)];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        expect_codes(&project.follow("nothing", &[]), &["TS2322"], &["TS1149", "TS1261"]);
        for (step, names) in [
            ("the directory", ["src/shared", "src/Shared"]),
            ("its file", ["src/shared/user.ts", "src/Shared/user.ts"]),
        ] {
            project.rename("src/shared", "src/Shared");
            expect_codes(&project.follow(step, &names), &["TS1261", "TS2322"], &["TS6053"]);
            project.rename("src/Shared", "src/shared");
            expect_codes(&project.follow(step, &names), &["TS2322"], &["TS1261", "TS6053"]);
        }
    }
}

/// The real path of a file of a linked package has the case of the disk on Windows, and no `include`
/// leads to it.
#[test]
fn follows_a_file_of_a_package_that_is_renamed_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main_with("lib")),
        ("libs/lib/package.json", r#"{ "name": "lib", "types": "user.ts" }"#),
        ("libs/lib/user.ts", &USER.replace("name()", "missing")),
    ];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[("node_modules/lib", "libs/lib")]);
        expect_codes(&project.follow("nothing", &[]), &["TS2339", "lib/user.ts"], &["User.ts"]);
        let names = ["libs/lib/user.ts", "libs/lib/User.ts"];
        project.rename(names[0], names[1]);
        let expected = if system == System::Windows { "lib/User.ts" } else { "lib/user.ts" };
        expect_codes(&project.follow("another name", &names), &["TS2339", expected], &[]);
        project.write("libs/lib/user.ts", USER);
        expect_codes(&project.follow("another text", &names), &["TS2322"], &["TS2339"]);
    }
}

/// The program has the file by the name in a relative import here, and an import by the link asks for its
/// real path.
#[test]
fn follows_a_file_of_a_package_with_two_names_that_is_renamed_in_another_case() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/main.ts", &main_with("../libs/lib/User")),
        ("src/other.ts", "export { User } from 'lib';\n"),
        ("libs/lib/package.json", r#"{ "name": "lib", "types": "user.ts" }"#),
        ("libs/lib/user.ts", USER),
    ];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[("node_modules/lib", "libs/lib")]);
        expect_codes(&project.follow("nothing", &[]), &["TS1149"], &[]);
        let names = ["libs/lib/user.ts", "libs/lib/User.ts"];
        project.rename(names[0], names[1]);
        let found = project.follow("another name", &names);
        if system == System::Windows {
            expect_codes(&found, &["TS2322"], &["TS1149"]);
        }
        project.rename(names[1], names[0]);
        expect_codes(&project.follow("the first name", &names), &["TS1149"], &[]);
    }
}

/// A text in memory can take the place of another one with a name in another case.
#[test]
fn follows_a_text_that_is_renamed_in_another_case() {
    let files = [("tsconfig.json", TSCONFIG), ("src/main.ts", &main_with("./user"))];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        let text = |name: &str| (project.path(name), Some(Arc::from(USER)));
        let old = text("src/user.ts");
        let gone = (old.0.clone(), None);
        let new = text("src/User.ts");
        let mut follow = |step: &str, texts: &[(String, Option<Arc<str>>)]| {
            project.compare(step, &Changes { texts: texts.to_vec(), ..Changes::default() })
        };
        expect_codes(&follow("a text", &[old]), &["TS2322"], &["TS1149"]);
        // It is the same file with the same text, until it is another file.
        expect_codes(&follow("the text", std::slice::from_ref(&new)), &["TS2322"], &["TS1149"]);
        expect_codes(&follow("another file", &[gone, new]), &["TS2322", "TS1149"], &[]);
    }
}

/// Someone can start in `c:\` and tell of the files in `C:/`, or always write a directory as it is not.
/// That is no other name of the file, so there is nothing more to do than for the text.
#[test]
fn follows_a_file_with_another_name_by_its_text_alone() {
    let files = [
        ("tsconfig.json", TSCONFIG),
        ("src/shared/user.ts", USER),
        ("src/main.ts", &main_with("./shared/user")),
    ];
    for (system, own, other) in [
        (System::Windows, "c:/Work/App", "C:/Work/App/src/shared/user.ts"),
        (System::Windows, "C:/Work/App", "c:/work/app/SRC/Shared/user.ts"),
        (System::MacOs, "/users/me/app", "/Users/me/App/src/shared/user.ts"),
    ] {
        let mut project = Project::new(system, &files, &[]);
        project.directory = own.to_string();
        project.follow("nothing", &[]);
        let mut read_after = |name: &str, text: &str, path: &str| {
            project.write(name, text);
            project.disk.read.lock().unwrap().clear();
            let changes = Changes { files: vec![path.to_string()], ..Changes::default() };
            project.program = project.program.take().map(|program| program.update(&changes));
            let mut read = std::mem::take(&mut *project.disk.read.lock().unwrap());
            read.sort_unstable();
            read.dedup();
            read
        };
        let name = "src/shared/user.ts";
        let expected = [format!("{own}/{name}")];
        assert_eq!(read_after(name, &USER.replace("name()", "missing"), other), expected);
        assert_eq!(read_after(name, USER, &expected[0]), expected);
        // A new file does need more.
        let read = read_after("src/more.ts", "export {};\n", &format!("{own}/src/more.ts"));
        assert!(read.contains(&format!("{own}/tsconfig.json")), "{read:?}");
    }
}

/// The program has the name of the import for a file, and the list of the project that of the disk.
#[test]
fn finds_a_file_with_another_name_in_the_list_of_a_project() {
    let composite = "\"compilerOptions\": { \"composite\": true, ";
    let files = [
        ("tsconfig.json", &*TSCONFIG.replace("\"compilerOptions\": { ", composite)),
        ("src/main.ts", &main_with("./User")),
        ("src/user.ts", USER),
    ];
    for system in SYSTEMS {
        let found = Project::new(system, &files, &[]).follow("nothing", &[]);
        expect_codes(&found, &["TS1261", "TS2322"], &["TS6307"]);
    }
}

/// TypeScript names a package of `@types` as its directory is called.
#[test]
fn follows_a_package_of_types_that_is_renamed_in_another_case() {
    let files = [
        ("tsconfig.json", &*TSCONFIG.replace("\"types\": []", "\"types\": [\"*\"]")),
        ("src/main.ts", "export {};\n"),
        ("node_modules/@types/thing/readme.md", "export {};\n"),
    ];
    for system in SYSTEMS {
        let mut project = Project::new(system, &files, &[]);
        let found = project.follow("nothing", &[]);
        assert!(found.contains("definition file for 'thing'"), "{found}");
        let names = ["node_modules/@types/thing", "node_modules/@types/Thing"];
        project.rename(names[0], names[1]);
        let names = names.map(|name| format!("{name}/readme.md"));
        let found = project.follow("another name", &[&names[0], &names[1]]);
        assert!(found.contains("definition file for 'Thing'"), "{found}");
    }
}
