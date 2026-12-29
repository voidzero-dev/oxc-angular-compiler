//! Writes a project of random files to the disk, to compare this crate with ngtsc:
//!
//! ```text
//! cargo run -p oxc_angular_project --example random -- <seed> <count of files> <directory>
//! node tools/oracle/main.cjs project <directory>/tsconfig.json --out <recording> --lenient
//! cargo run -p oxc_angular_project --example describe -- <recording> <directory> --host
//! ```
//!
//! `tests/random.rs` says what is in it.

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::fs;
use std::path::Path;

use serde_json::json;

use random::RandomProject;

#[path = "../tests/random.rs"]
#[expect(dead_code, reason = "the project is not edited here")]
mod random;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [seed, count, directory] = arguments.as_slice() else {
        println!("random <seed> <count of files> <directory>");
        return;
    };
    let seed = seed.parse().expect("the seed is a number");
    let project = RandomProject::new(seed, count.parse().expect("the count is a number"), false);
    let directory = Path::new(directory);
    let write = |name: &str, text: &str| {
        let file = directory.join(name);
        fs::create_dir_all(file.parent().expect("it is in the directory"))
            .and_then(|()| fs::write(&file, text))
            .unwrap_or_else(|error| panic!("cannot write {}: {error}", file.display()));
    };
    for (name, text) in project.texts() {
        write(name, text);
    }
    let options = json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "ES2022",
            "moduleResolution": "bundler",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "skipLibCheck": true,
            "types": [],
            "experimentalDecorators": true,
            "noEmit": true,
        },
        "angularCompilerOptions": {"strictTemplates": true},
        "files": project.sources().collect::<Vec<_>>(),
    });
    write("tsconfig.json", &format!("{options:#}\n"));
}
