//! A program that follows changes reports what a new one does.
//!
//! [`follows_random_edits`] changes the fixtures of the repository at random and compares all that is
//! reported. The same can be done with a project on the disk, which is changed in place:
//!
//! ```text
//! UPDATES_PROJECT=<tsconfig of a copy> UPDATES_SEED=1 UPDATES_STEPS=300 \
//!     cargo test --release -p oxc_angular_typecheck -- --ignored --nocapture updates::project
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxc_angular_typecheck::check_file::TemplateMapping;
use oxc_angular_typecheck::compile::Stage;
use oxc_angular_typecheck::driver::{DriverOptions, read_configuration};
use oxc_angular_typecheck::{Changes, NgProgram, Overlay};

use crate::cases;

/// All that a program reports, and the type-check files, which show more than the errors in them.
pub fn describe(program: &NgProgram) -> String {
    let mut out = String::new();
    if !program.config_errors().is_empty() {
        program.config_errors().iter().for_each(|it| out.push_str(&cases::lines(it)));
        return out;
    }
    for stage in Stage::ALL {
        writeln!(out, "## {stage:?}").unwrap();
        for diagnostic in program.stages().run(stage) {
            write!(out, "{:?} {:?} ", diagnostic.source, diagnostic.type_check_id).unwrap();
            out.push_str(&cases::lines(&diagnostic));
        }
    }
    for file in &program.compilation().check_files {
        write!(out, "## {}\n{}", file.path, file.text).unwrap();
    }
    out
}

fn open(overlay: &Arc<Overlay>, project: &str, options: &DriverOptions) -> NgProgram {
    let config = read_configuration(project, "/", overlay);
    NgProgram::open(config, overlay, options.clone())
}

/// A sequence of numbers that a seed decides (xorshift).
struct Random(u64);

impl Random {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 8
    }

    fn below(&mut self, count: usize) -> usize {
        usize::try_from(self.next() % count.max(1) as u64).unwrap()
    }

    /// Whether something happens that has this chance in a hundred.
    fn percent(&mut self, chance: usize) -> bool {
        self.below(100) < chance
    }

    fn pick<'t, T>(&mut self, from: &'t [T]) -> Option<&'t T> {
        from.get(self.below(from.len()))
    }

    fn word(&mut self, from: &[&'static str]) -> &'static str {
        self.pick(from).copied().unwrap_or_default()
    }
}

/// A file with a new text; `None` removes it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Edit {
    path: String,
    text: Option<String>,
}

type Step = Vec<Edit>;

/// Where the files of a project are.
struct World {
    /// The files that may be changed, as they are.
    files: BTreeMap<String, String>,
    overlay: Arc<Overlay>,
    /// Whether the files are on the disk, and not in the overlay.
    is_on_disk: bool,
}

impl World {
    fn apply(&mut self, step: &Step) -> Changes {
        let mut changes = Changes::default();
        for Edit { path, text } in step {
            match text {
                Some(text) => self.files.insert(path.clone(), text.clone()),
                None => self.files.remove(path),
            };
            if self.is_on_disk {
                match text {
                    Some(text) => {
                        std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
                        std::fs::write(path, text).unwrap();
                    }
                    None => drop(std::fs::remove_file(path)),
                }
                changes.files.push(path.clone());
            } else {
                changes.texts.push((path.clone(), text.as_deref().map(Arc::from)));
            }
        }
        changes
    }

    /// Has the files as they were.
    fn reset(&mut self, files: &BTreeMap<String, String>) {
        let mut step = Step::new();
        for path in self.files.keys().filter(|path| !files.contains_key(*path)) {
            step.push(Edit { path: path.clone(), text: None });
        }
        for (path, text) in files.iter().filter(|(path, text)| self.files.get(*path) != Some(*text))
        {
            step.push(Edit { path: path.clone(), text: Some(text.clone()) });
        }
        for (path, text) in self.apply(&step).texts {
            match text {
                Some(text) => self.overlay.set(&path, text),
                None => self.overlay.remove(&path),
            };
        }
    }
}

const TYPES: &[&str] =
    &["string", "number", "boolean", "any", "unknown", "null", "string[]", "Date", "never"];

/// The places of the identifiers of a text.
fn identifiers(text: &str) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let is_part = c.is_ascii_alphanumeric() || c == '_' || c == '$';
        match start {
            None if is_part && !c.is_ascii_digit() => start = Some(at),
            Some(from) if !is_part => {
                found.push((from, at));
                start = None;
            }
            _ => {}
        }
    }
    found
}

fn replaced(text: &str, from: usize, to: usize, new: &str) -> String {
    format!("{}{new}{}", &text[..from], &text[to..])
}

/// One of the places of a word, and the place after it.
fn find(random: &mut Random, text: &str, word: &str) -> Option<(usize, usize)> {
    let all: Vec<usize> = text.match_indices(word).map(|(at, _)| at).collect();
    random.pick(&all).map(|&at| (at, at + word.len()))
}

/// The byte of a character.
fn some_place(random: &mut Random, text: &str) -> usize {
    let mut at = random.below(text.len() + 1);
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Changes a text in a way that any language allows.
fn mutate(random: &mut Random, text: &str, other: &str) -> Option<String> {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    let line = random.below(lines.len());
    match random.below(9) {
        0 => drop((line < lines.len()).then(|| lines.remove(line))),
        1 => lines.insert(line, lines.get(line).copied()?),
        2 => {
            let other = random.below(lines.len());
            lines.swap(line, other);
        }
        3 => lines.insert(line, "\n"),
        4 | 5 => {
            let (from, to) = *random.pick(&identifiers(text))?;
            let &(other_from, other_to) = random.pick(&identifiers(other))?;
            return Some(replaced(text, from, to, &other[other_from..other_to]));
        }
        6 => {
            // All places of a name.
            let (from, to) = *random.pick(&identifiers(text))?;
            let name = &text[from..to];
            let mut new = String::new();
            let mut last = 0;
            for (from, to) in identifiers(text) {
                if text[from..to] == *name {
                    write!(new, "{}{name}2", &text[last..from]).unwrap();
                    last = to;
                }
            }
            return Some(new + &text[last..]);
        }
        7 => {
            // As while somebody types.
            let at = some_place(random, text);
            let end = text[at..].char_indices().nth(random.below(8)).map_or(at, |(to, _)| at + to);
            return Some(replaced(text, at, end, ""));
        }
        _ => {
            let from = some_place(random, text);
            let to = text[from..].find('\n').map_or(text.len(), |to| from + to);
            return Some(replaced(text, from, to, ""));
        }
    }
    Some(lines.concat())
}

/// Removes, repeats or adds a name in a list such as `imports: [A, B]`.
fn change_list(random: &mut Random, text: &str, other: &str) -> Option<String> {
    let names =
        ["imports: [", "exports: [", "declarations: [", "hostDirectives: [", "providers: ["];
    let name = random.word(&names);
    let (_, start) = find(random, text, name)?;
    let end = start + text[start..].find(']')?;
    let mut items: Vec<&str> =
        text[start..end].split(',').map(str::trim).filter(|it| !it.is_empty()).collect();
    let both = format!("{other}\n{text}");
    let classes: Vec<&str> = both
        .match_indices("class ")
        .filter_map(|(at, name)| both[at + name.len()..].split([' ', '<', '{', '\n']).next())
        .collect();
    match random.below(3) {
        0 if !items.is_empty() => drop(items.remove(random.below(items.len()))),
        1 if !items.is_empty() => items.push(items[random.below(items.len())]),
        _ => items.push(random.pick(&classes)?),
    }
    Some(replaced(text, start, end, &items.join(", ")))
}

/// Changes something that other files can see.
fn change_source(random: &mut Random, text: &str, other: &str) -> Option<String> {
    let swap = |random: &mut Random, words: &[&'static str]| {
        let from = random.word(words);
        let to = random.word(words);
        let (start, end) = find(random, text, from)?;
        (from != to).then(|| replaced(text, start, end, to))
    };
    match random.below(20) {
        0 => {
            let (_, start) = find(random, text, "selector: '")?;
            let end = start + text[start..].find('\'')?;
            let new =
                random.word(&["a", "div", "[title]", "app-x, [x]", "", ".x", "button[title]"]);
            Some(replaced(text, start, end, new))
        }
        1 => {
            let to = format!(": {}", random.word(TYPES));
            let from = format!(": {}", random.word(TYPES));
            let (start, end) = find(random, text, &from)?;
            Some(replaced(text, start, end, &to))
        }
        2 => {
            let mark = random
                .word(&["@Input(", "@Output(", "input(", "input<", "output(", "output<", "model("]);
            let (start, end) = find(random, text, mark)?;
            match random.below(3) {
                0 => Some(replaced(text, end - 1, end, "['renamed'](")),
                1 if mark == "@Input(" && text[end..].starts_with(')') => {
                    let new = random.word(&[
                        "'other'",
                        "{ required: true }",
                        "{ alias: 'x', transform: (v: string) => v }",
                    ]);
                    Some(replaced(text, end, end, new))
                }
                _ => {
                    // The name of the property.
                    let line = text[..start].rfind('\n').map_or(0, |at| at + 1);
                    let line_end = start + text[start..].find('\n')?;
                    let places = identifiers(&text[line..line_end]);
                    let &(from, to) = random.pick(&places)?;
                    Some(replaced(text, line + from, line + to, "renamed"))
                }
            }
        }
        3 => swap(random, &["booleanAttribute", "numberAttribute", "String"]),
        4 => {
            let (start, end) = find(random, text, " extends ")?;
            let to = end + text[end..].find([' ', '{'])?;
            Some(replaced(text, start, to, ""))
        }
        5..=7 => change_list(random, text, other),
        8 | 9 => {
            let (start, end) = find(random, text, "export ")?;
            Some(match random.below(3) {
                0 => replaced(text, start, end, ""),
                1 => replaced(text, start, start, "// "),
                _ => replaced(text, start, end, "export default "),
            })
        }
        10 => swap(random, &["private ", "protected ", "public ", "readonly ", "static ", ""]),
        11 => {
            // The body of a function or class.
            let (_, end) = find(random, text, "{\n")?;
            let new = random.word(&[
                "const added = 1;\n",
                "return 1 as any;\n",
                "added = 1;\n",
                "added(): void {}\n",
                "/** @deprecated */\n",
            ]);
            Some(replaced(text, end, end, new))
        }
        12 => {
            let new = random.word(&[
                "export interface Added { name: string }\n",
                "declare global { interface Window { added: string } }\n",
                "declare module './main' { interface Added { more: string } }\n",
                "export * from './added';\n",
                "import { added } from './added';\n",
                "export class Added { private added = 1; }\n",
                "// @ts-nocheck\n",
                "/// <reference types=\"added\" />\n",
                "\u{feff}",
                "export {};\n",
            ]);
            Some(if random.percent(50) { format!("{new}{text}") } else { format!("{text}{new}") })
        }
        13 => swap(random, &["'./", "'../", "'./missing/"]),
        14 => swap(random, &["standalone: true", "standalone: false", "selector: 'x'"]),
        15 => swap(random, &["true", "false", "1", "''", "null"]),
        16 => {
            let new = random.word(&[
                "// @ts-ignore\n",
                "// @ts-expect-error\n",
                "/* a comment */\n",
                "\n\n",
            ]);
            let line = random.below(text.lines().count() + 1);
            let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
            lines.insert(line.min(lines.len()), new);
            Some(lines.concat())
        }
        _ => mutate(random, text, other),
    }
}

fn change_template(random: &mut Random, text: &str, other: &str) -> Option<String> {
    if random.percent(50) {
        return mutate(random, text, other);
    }
    let new = random.word(&[
        "{{ missing }}",
        "<app-x [name]=\"1\"></app-x>",
        "<div [title]=\"1\" (click)=\"clicked($event)\"></div>",
        "@if (a; as b) { {{ b }} }",
        "@for (a of b; track a) { {{ a | async }} }",
        "<ng-content select=\"x\"></ng-content>",
        "<ng-template #x let-y></ng-template>",
        "<unknown-element unknown=\"1\" [unknown]=\"1\"></unknown-element>",
        "</div>",
        "{{ 1 | missing }}",
        "@let x = 1;",
        "@defer { <app-x /> }",
    ]);
    let line = random.below(text.lines().count() + 1);
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines.insert(line.min(lines.len()), new);
    Some(lines.concat())
}

/// Sets an option of a tsconfig.
fn change_tsconfig(random: &mut Random, text: &str) -> Option<String> {
    let compiler = [
        "\"strict\": false",
        "\"strict\": true",
        "\"noUnusedLocals\": true",
        "\"noImplicitAny\": false",
        "\"exactOptionalPropertyTypes\": true",
        "\"skipLibCheck\": false",
        "\"isolatedModules\": true",
        "\"experimentalDecorators\": false",
        "\"unknownOption\": 1",
        "\"moduleResolution\": \"node\"",
        "\"noLib\": true",
    ];
    let angular = [
        "\"strictTemplates\": false",
        "\"strictTemplates\": true",
        "\"strictInputTypes\": false",
        "\"strictAttributeTypes\": false",
        "\"typeCheckHostBindings\": false",
        "\"preserveWhitespaces\": true",
        "\"strictStandalone\": true",
        "\"extendedDiagnostics\": { \"defaultCategory\": \"error\" }",
        "\"extendedDiagnostics\": { \"defaultCategory\": \"what\" }",
        "\"strictInjectionParameters\": true",
        "\"_enableSelectorless\": true",
    ];
    Some(match random.below(10) {
        0 => text.replacen('{', "", 1),
        1..=4 => {
            // The last one of two options with a name counts.
            let (_, at) = find(random, text, "\"compilerOptions\": {")?;
            let end = at + text[at..].find("\n  }").unwrap_or_default();
            let comma = if text[at..end].trim_end().ends_with(',') { "" } else { "," };
            replaced(text, end, end, &format!("{comma} {}", random.word(&compiler)))
        }
        5..=8 if !text.contains("\"angularCompilerOptions\"") => {
            let end = text.rfind('}')?;
            let new = random.word(&angular);
            replaced(text, end, end, &format!(", \"angularCompilerOptions\": {{ {new} }} "))
        }
        5..=8 => {
            let (_, at) = find(random, text, "\"angularCompilerOptions\": {")?;
            replaced(text, at, at, &format!(" {}, ", random.word(&angular)))
        }
        _ => {
            let (_, at) = find(random, text, "\"files\": [")?;
            let name =
                random.word(&["\"src/added.ts\", ", "\"src/added.d.ts\", ", "\"src/none.ts\", "]);
            replaced(text, at, at, name)
        }
    })
}

/// Makes edits of a project.
struct Editor {
    random: Random,
    originals: BTreeMap<String, String>,
    /// The files that are likely to matter.
    candidates: Vec<String>,
}

impl Editor {
    fn text_for(&mut self, files: &BTreeMap<String, String>, path: &str) -> Option<String> {
        let random = &mut self.random;
        let other = random.pick(&self.candidates).cloned().unwrap_or_default();
        let other = files.get(&other).cloned().unwrap_or_default();
        let text = files.get(path)?;
        let is_like = |extension: &str| path.ends_with(extension);
        if is_like(".ts") {
            change_source(random, text, &other)
        } else if is_like(".html") {
            change_template(random, text, &other)
        } else if is_like(".json") && path.contains("tsconfig") {
            change_tsconfig(random, text)
        } else {
            mutate(random, text, &other)
        }
    }

    fn edit(&mut self, files: &BTreeMap<String, String>) -> Option<Edit> {
        let changed: BTreeSet<&String> = self
            .originals
            .iter()
            .filter(|(path, text)| files.get(*path) != Some(*text))
            .map(|(path, _)| path)
            .chain(files.keys().filter(|path| !self.originals.contains_key(*path)))
            .collect();
        let changed: Vec<&String> = changed.into_iter().collect();
        // A project where everything is broken shows little.
        if self.random.percent(25 + 8 * changed.len()) && !changed.is_empty() {
            let path = (*self.random.pick(&changed)?).clone();
            let text = self.originals.get(&path).cloned();
            return Some(Edit { path, text });
        }
        let candidate = self.random.pick(&self.candidates)?.clone();
        match self.random.below(20) {
            0 => Some(Edit { path: candidate, text: None }),
            1 => {
                // Something that is looked for, or that `include` finds.
                let text = files.get(&candidate)?.clone();
                let directory = candidate.rsplit_once('/')?.0;
                let extension = candidate.rsplit_once('.')?.1;
                let name = self.random.word(&["added", "missing", "index", "main", "added.d"]);
                Some(Edit { path: format!("{directory}/{name}.{extension}"), text: Some(text) })
            }
            2 => Some(Edit { path: candidate, text: Some(String::new()) }),
            3 => {
                // The same text again.
                let text = files.get(&candidate).cloned();
                Some(Edit { path: candidate, text })
            }
            _ => {
                let text = self.text_for(files, &candidate)?;
                Some(Edit { path: candidate, text: Some(text) })
            }
        }
    }

    fn step(&mut self, files: &BTreeMap<String, String>) -> Step {
        let count = if self.random.percent(80) { 1 } else { 1 + self.random.below(4) };
        let mut files = files.clone();
        let mut step = Step::new();
        for _ in 0..count {
            let Some(edit) = std::iter::repeat_with(|| self.edit(&files)).take(50).flatten().next()
            else {
                break;
            };
            if let Some(text) = &edit.text {
                files.insert(edit.path.clone(), text.clone());
            } else {
                files.remove(&edit.path);
            }
            step.retain(|known: &Edit| known.path != edit.path);
            step.push(edit);
        }
        step
    }
}

/// How long the updates and the new programs took.
#[derive(Default)]
struct Statistics {
    updates: Duration,
    opens: Duration,
}

/// Follows some steps from the start, and compares what is there after the last one.
fn is_same(
    world: &mut World,
    project: &str,
    options: &DriverOptions,
    start: &BTreeMap<String, String>,
    steps: &[Step],
) -> bool {
    world.reset(start);
    let mut program = open(&world.overlay, project, options);
    describe(&program);
    for step in steps {
        program = program.update(&world.apply(step));
        describe(&program);
    }
    describe(&program) == describe(&open(&world.overlay, project, options))
}

/// Finds fewer steps after which there is a difference.
fn shrink(
    world: &mut World,
    project: &str,
    options: &DriverOptions,
    start: &BTreeMap<String, String>,
    steps: &[Step],
) -> (BTreeMap<String, String>, Vec<Step>) {
    let state_before = |count: usize| {
        let mut files = start.clone();
        for Edit { path, text } in steps[..count].iter().flatten() {
            match text {
                Some(text) => files.insert(path.clone(), text.clone()),
                None => files.remove(path),
            };
        }
        files
    };
    // From how late a start it can still be seen.
    let mut count = 1;
    while count < steps.len()
        && is_same(
            world,
            project,
            options,
            &state_before(steps.len() - count),
            &steps[steps.len() - count..],
        )
    {
        count = (count * 2).min(steps.len());
    }
    let start = state_before(steps.len() - count);
    let mut steps = steps[steps.len() - count..].to_vec();
    let mut size = steps.len() / 2;
    while size > 0 {
        let mut at = 0;
        while at + size < steps.len() {
            let mut fewer = steps.clone();
            fewer.drain(at..at + size);
            if is_same(world, project, options, &start, &fewer) {
                at += size;
            } else {
                steps = fewer;
            }
        }
        size /= 2;
    }
    (start, steps)
}

fn diff(before: &str, after: &str) -> String {
    let diff = similar::TextDiff::from_lines(before, after);
    diff.unified_diff().context_radius(3).to_string()
}

/// Changes a project at random, and compares the program after each step with a new one.
fn follow(
    world: &mut World,
    project: &str,
    options: &DriverOptions,
    seed: u64,
    count: usize,
) -> Statistics {
    let start = world.files.clone();
    let mut program = open(&world.overlay, project, options);
    describe(&program);
    let candidates = candidates(world, project, &program);
    let mut editor = Editor { random: Random::new(seed), originals: start.clone(), candidates };
    let mut steps: Vec<Step> = Vec::new();
    let mut statistics = Statistics::default();
    for index in 0..count {
        let step = editor.step(&world.files);
        let changes = world.apply(&step);
        steps.push(step);
        let lap = Instant::now();
        program = program.update(&changes);
        let actual = describe(&program);
        statistics.updates += lap.elapsed();
        let lap = Instant::now();
        let expected = describe(&open(&world.overlay, project, options));
        statistics.opens += lap.elapsed();
        if actual == expected {
            continue;
        }
        let difference = diff(&expected, &actual);
        drop(program);
        let (start, steps) = shrink(world, project, options, &start, &steps);
        let mut files = start.clone();
        let mut report = String::new();
        for (number, Edit { path, text }) in
            steps.iter().enumerate().flat_map(|(at, step)| step.iter().map(move |edit| (at, edit)))
        {
            let before = files.get(path).cloned().unwrap_or_default();
            let what = if text.is_some() { "changes" } else { "removes" };
            let after = text.clone().unwrap_or_default();
            writeln!(report, "step {number} {what} {path}\n{}", diff(&before, &after)).unwrap();
            files.insert(path.clone(), after);
        }
        world.reset(&start);
        let mut program = open(&world.overlay, project, options);
        for step in &steps {
            describe(&program);
            program = program.update(&world.apply(step));
        }
        let shrunk = diff(&describe(&open(&world.overlay, project, options)), &describe(&program));
        panic!(
            "{project}: seed {seed}, step {index}: an update differs from a new program (-)\n{difference}\n\
             It takes these steps:\n{report}\nand then (- new, + updated)\n{shrunk}"
        );
    }
    statistics
}

/// The files to change: the sources of the program, their templates, and the configuration.
fn candidates(world: &World, project: &str, program: &NgProgram) -> Vec<String> {
    let mut files: BTreeSet<String> =
        program.session().source_files().map(str::to_string).collect();
    for class in program.compilation().check_files.iter().flat_map(|file| &file.classes) {
        if let Some(TemplateMapping::External(template)) = &class.template {
            files.insert(template.text.name.clone());
        }
    }
    files.retain(|file| world.files.contains_key(file));
    let count = files.len();
    // The others are few or do not matter, and are changed less often.
    let mut candidates: Vec<String> = files.into_iter().collect();
    candidates = std::iter::repeat_n(candidates, 1 + 40 / count.max(1)).flatten().collect();
    let is_other = |path: &&String| {
        path.starts_with(project.rsplit_once('/').unwrap_or_default().0)
            || path.contains("tsconfig")
            || path.contains("/packages/")
    };
    candidates.extend(world.files.keys().filter(is_other).take(200).cloned());
    candidates
}

/// Puts the files of a directory into `files`, by their path after `prefix`.
fn read_directory(directory: &Path, prefix: &str, files: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().unwrap();
        let path = format!("{prefix}/{name}");
        if kind.is_dir() {
            if !matches!(name.as_str(), "node_modules" | ".git" | "dist") {
                read_directory(&entry.path(), &path, files);
            }
        } else if kind.is_file()
            && [".ts", ".html", ".css", ".scss", ".json"].iter().any(|it| name.ends_with(it))
            && let Ok(text) = std::fs::read_to_string(entry.path())
        {
            files.insert(path, text);
        }
    }
}

/// Some seeds of each fixture in memory.
#[test]
fn follows_random_edits() {
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxc_angular_project/tests/fixtures");
    let mut files = BTreeMap::new();
    read_directory(&directory, "/project", &mut files);
    let number = |name: &str, default: u64| {
        std::env::var(name).ok().and_then(|it| it.parse().ok()).unwrap_or(default)
    };
    let (seed, seeds) = (number("UPDATES_SEED", 1), number("UPDATES_SEEDS", 1));
    let steps = usize::try_from(number("UPDATES_STEPS", 6)).unwrap();
    let overlay = Overlay::in_memory();
    let mut world = World { files: BTreeMap::new(), overlay, is_on_disk: false };
    let mut projects: Vec<String> =
        files.keys().filter(|path| path.ends_with("/tsconfig.json")).cloned().collect();
    if let Ok(only) = std::env::var("UPDATES_ONLY") {
        projects.retain(|project| project.contains(&only));
    }
    assert!(!projects.is_empty());
    for (project, seed) in projects.iter().flat_map(|it| (seed..seed + seeds).map(move |s| (it, s)))
    {
        let own = format!("{}/", project.rsplit_once('/').unwrap().0);
        let is_used = |path: &&String| {
            path.starts_with(&own) || path.contains("/packages/") || path.contains("tsconfig.base")
        };
        let used: Vec<_> = files.keys().filter(is_used).cloned().collect();
        world.reset(&used.into_iter().map(|path| (path.clone(), files[&path].clone())).collect());
        follow(&mut world, project, &cases::one_checker(), seed, steps);
    }
}

/// A project on the disk; see the module.
#[test]
#[ignore = "needs a project, which it changes"]
#[expect(clippy::print_stdout, reason = "the numbers are for who runs it")]
fn project() {
    let Ok(project) = std::env::var("UPDATES_PROJECT") else { return };
    let number = |name: &str, default: u64| {
        std::env::var(name).ok().and_then(|it| it.parse().ok()).unwrap_or(default)
    };
    let root = std::env::var("UPDATES_ROOT")
        .unwrap_or_else(|_| project.rsplit_once('/').unwrap().0.to_string());
    let mut files = BTreeMap::new();
    read_directory(Path::new(&root), &root, &mut files);
    let start = files.clone();
    let mut world = World { files, overlay: Overlay::on_disk(), is_on_disk: true };
    let options = DriverOptions { allow_missing_styles: true, ..DriverOptions::default() };
    let (seed, seeds) = (number("UPDATES_SEED", 1), number("UPDATES_SEEDS", 1));
    let steps = usize::try_from(number("UPDATES_STEPS", 100)).unwrap();
    for seed in seed..seed + seeds {
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            follow(&mut world, &project, &options, seed, steps)
        }));
        world.reset(&start);
        match found {
            Ok(Statistics { updates, opens }) => println!(
                "{project}: seed {seed}: {steps} steps are the same; {updates:.1?} for the updates, {opens:.1?} for new programs"
            ),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}
