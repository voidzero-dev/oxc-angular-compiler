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
use std::hash::BuildHasher as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxc_angular_typecheck::check_file::TemplateMapping;
use oxc_angular_typecheck::compile::Stage;
use oxc_angular_typecheck::driver::{DriverOptions, read_configuration};
use oxc_angular_typecheck::{Changes, NgProgram, Overlay};
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::cases;

/// What [`describe`] has before the files that a program depends on.
const FILES: &str = "## Files\n";

/// All that a program reports, the type-check files, which show more than the errors in them, and the
/// files that it depends on.
pub fn describe(program: &NgProgram) -> String {
    let mut out = String::new();
    if !program.config_errors().is_empty() {
        program.config_errors().iter().for_each(|it| out.push_str(&cases::lines(it)));
        return out;
    }
    // The texts of the files are printed as well, around the place of a diagnostic.
    let hasher = FxBuildHasher;
    let mut texts: FxHashMap<*const u8, u64> = FxHashMap::default();
    for stage in Stage::ALL {
        writeln!(out, "## {stage:?}").unwrap();
        let found = program.stages().run(stage);
        for diagnostic in &found {
            write!(out, "{:?} {:?} ", diagnostic.source, diagnostic.type_check_id).unwrap();
            let related = diagnostic.related.iter().filter_map(|it| it.location.as_ref());
            for location in diagnostic.location.iter().chain(related) {
                let text = &location.file.text;
                let hash = texts.entry(text.as_ptr()).or_insert_with(|| hasher.hash_one(text));
                write!(out, "{hash:x} ").unwrap();
            }
            out.push_str(&cases::lines(diagnostic));
        }
        // The addresses are only different for as long as the diagnostics live.
        texts.clear();
    }
    for file in &program.compilation().check_files {
        write!(out, "## {}\n{}", file.path, file.text).unwrap();
    }
    out.push_str(FILES);
    out.extend(program.used_files().into_iter().map(|name| name + "\n"));
    out
}

/// What [`describe`] says without the files that the program depends on.
pub fn without_files(mut description: String) -> String {
    description.truncate(description.find(FILES).unwrap_or(description.len()));
    description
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

/// Edits at the same time, and what is asked of the program that follows them.
///
/// Only what was asked for is kept, so a program that has not been asked everything can go wrong in
/// other ways. It is only compared with a new one if all stages are asked.
#[derive(Clone, Debug, Default)]
struct Step {
    edits: Vec<Edit>,
    stages: Vec<Stage>,
}

impl Step {
    /// What is asked of a program before the first edit.
    fn first(stages: &[Stage]) -> Self {
        Self { edits: Vec::new(), stages: stages.to_vec() }
    }

    fn is_compared(&self) -> bool {
        self.stages.len() == Stage::ALL.len()
    }

    fn ask(&self, program: &NgProgram) {
        for &stage in &self.stages {
            drop(program.stages().run(stage));
        }
    }
}

/// Where the files of a project are.
struct World {
    /// The files that may be changed, as they are.
    files: BTreeMap<String, String>,
    overlay: Arc<Overlay>,
    /// Whether the files are on the disk, and not in the overlay.
    is_on_disk: bool,
}

impl World {
    fn apply(&mut self, edits: &[Edit]) -> Changes {
        let mut changes = Changes::default();
        for Edit { path, text } in edits {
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
        let mut step = Vec::new();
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
            lines.get(line)?;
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
                "import { added } from added.more;\n",
                "import type { added } from",
                "\u{feff}",
                "export {};\n",
            ]);
            Some(if random.percent(50) { format!("{new}{text}") } else { format!("{text}{new}") })
        }
        13 => swap(random, &["'./", "'../", "'./missing/"]),
        14 if random.percent(50) => {
            let (_, start) = find(random, text, "templateUrl: '")?;
            let end = start + text[start..].find('\'')?;
            Some(replaced(text, start, end, random.word(&["./missing.html", "./other.html"])))
        }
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
        let mut edits = Vec::new();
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
            edits.retain(|known: &Edit| known.path != edit.path);
            edits.push(edit);
        }
        Step { edits, stages: self.stages().to_vec() }
    }

    fn stages(&mut self) -> &'static [Stage] {
        let stage = self.random.below(Stage::ALL.len());
        match self.random.below(20) {
            0 => &[],
            1..=3 => &Stage::ALL[..stage],
            4..=5 => &Stage::ALL[stage..=stage],
            _ => &Stage::ALL,
        }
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
    for step in steps {
        program = program.update(&world.apply(&step.edits));
        step.ask(&program);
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
        for Edit { path, text } in steps[..count].iter().flat_map(|step| &step.edits) {
            match text {
                Some(text) => files.insert(path.clone(), text.clone()),
                None => files.remove(path),
            };
        }
        files
    };
    let steps_from = |at: usize| {
        let first = (at > 0).then(|| Step::first(&Stage::ALL));
        first.into_iter().chain(steps[at..].iter().cloned()).collect::<Vec<_>>()
    };
    // From how late a start it can still be seen.
    let mut at = steps.len() - 1;
    while at > 0 && is_same(world, project, options, &state_before(at), &steps_from(at)) {
        at = steps.len().saturating_sub(2 * (steps.len() - at));
    }
    let (start, mut steps) = (state_before(at), steps_from(at));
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

pub fn diff(before: &str, after: &str) -> String {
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
    let candidates = candidates(world, project, &program);
    let mut editor = Editor { random: Random::new(seed), originals: start.clone(), candidates };
    let first = Step::first(editor.stages());
    first.ask(&program);
    let mut steps = vec![first];
    let mut statistics = Statistics::default();
    for index in 0..count {
        let step = editor.step(&world.files);
        let changes = world.apply(&step.edits);
        let lap = Instant::now();
        program = program.update(&changes);
        // The last one is always compared.
        if !step.is_compared() && index + 1 < count {
            step.ask(&program);
            statistics.updates += lap.elapsed();
            steps.push(step);
            continue;
        }
        steps.push(step);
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
        for (number, step) in steps.iter().enumerate() {
            for Edit { path, text } in &step.edits {
                let before = files.get(path).cloned().unwrap_or_default();
                let what = if text.is_some() { "changes" } else { "removes" };
                let after = text.clone().unwrap_or_default();
                writeln!(report, "step {number} {what} {path}\n{}", diff(&before, &after)).unwrap();
                files.insert(path.clone(), after);
            }
            writeln!(report, "step {number} asks {:?}", step.stages).unwrap();
        }
        world.reset(&start);
        let mut program = open(&world.overlay, project, options);
        for step in &steps {
            program = program.update(&world.apply(&step.edits));
            step.ask(&program);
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
        } else if !kind.is_symlink()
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
    assert_ne!(projects.len(), 0);
    for (project, seed) in projects.iter().flat_map(|it| (seed..seed + seeds).map(move |s| (it, s)))
    {
        let own = format!("{}/", project.rsplit_once('/').unwrap().0);
        let is_used = |path: &str| {
            path.starts_with(&own) || path.contains("/packages/") || path.contains("tsconfig.base")
        };
        let used = files.iter().filter(|(path, _)| is_used(path));
        world.reset(&used.map(|(path, text)| (path.clone(), text.clone())).collect());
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

/// A project on the disk, whose program is compared with a new one after each change.
pub struct Watched {
    directory: String,
    overlay: Arc<Overlay>,
    options: DriverOptions,
    program: Option<NgProgram>,
}

impl Watched {
    pub fn new(name: &str, files: &[(&str, &str)]) -> Self {
        Self::with(name, files, |_| cases::one_checker())
    }

    /// The options can need the directory of the project.
    pub fn with(
        name: &str,
        files: &[(&str, &str)],
        options: impl FnOnce(&str) -> DriverOptions,
    ) -> Self {
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let directory = cases::real_path(&directory);
        let options = options(&directory);
        let mut watched = Self { directory, overlay: Overlay::on_disk(), options, program: None };
        for (path, text) in files {
            watched.write(path, text);
        }
        let program = open(&watched.overlay, &watched.directory, &watched.options);
        watched.program = Some(program);
        watched.compare("the first program", &Changes::default());
        watched
    }

    pub fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.directory)
    }

    pub fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.path(name);
        std::fs::create_dir_all(Path::new(&path).parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn remove(&self, name: &str) {
        std::fs::remove_file(self.path(name)).unwrap();
    }

    /// All that is reported after the changes, which has to be what a new program reports.
    fn compare(&mut self, step: &str, changes: &Changes) -> String {
        let program = self.program.take().unwrap().update(changes);
        let actual = describe(&program);
        self.program = Some(program);
        let config = read_configuration(&self.directory, "/", &self.overlay);
        let expected = if config.errors.is_empty() {
            describe(&NgProgram::open(config, &self.overlay, self.options.clone()))
        } else {
            config.errors.iter().map(cases::lines).collect()
        };
        assert!(actual == expected, "{step} (- new, + updated)\n{}", diff(&expected, &actual));
        without_files(actual)
    }

    /// Tells the program of files that have changed.
    pub fn follow(&mut self, step: &str, files: &[&str]) -> String {
        let files = files.iter().map(|name| self.path(name)).collect();
        self.compare(step, &Changes { files, ..Changes::default() })
    }

    /// The files of the project that the reports depend on.
    pub fn used_files(&self) -> Vec<String> {
        let files = self.program.as_ref().unwrap().used_files();
        let start = self.path("");
        let mut files: Vec<_> =
            files.iter().filter_map(|name| name.strip_prefix(&start)).map(str::to_string).collect();
        files.sort_unstable();
        files
    }
}

/// Has the errors with these codes, and no others of these.
#[track_caller]
pub fn expect_codes(found: &str, there: &[&str], gone: &[&str]) {
    for code in there {
        assert!(found.contains(code), "no {code} in\n{found}");
    }
    for code in gone {
        assert!(!found.contains(code), "{code} in\n{found}");
    }
}

/// What a watcher tells of files on the disk.
#[test]
fn follows_files_on_the_disk() {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oxc_angular_project/tests/fixtures/packages");
    let base = format!(
        r#"{{ "compilerOptions": {{ "strict": true, "skipLibCheck": true, "types": [], "lib": ["es2022", "dom"],
            "module": "es2022", "moduleResolution": "bundler", "experimentalDecorators": true,
            "paths": {{ "@angular/*": ["{}/@angular/*"] }} }} }}"#,
        cases::real_path(&packages)
    );
    let tsconfig = r#"{ "extends": "./tsconfig.base.json", "include": ["src"],
        "angularCompilerOptions": { "strictTemplates": true } }"#;
    let main = "import { Component } from '@angular/core';
import { later } from './later';
import { some } from 'some';
@Component({ selector: 'app-main', templateUrl: './main.html', styleUrls: ['./main.css'] })
export class Main { name: string = some; count: number = later; }
";
    let mut watched = Watched::new(
        "updates",
        &[
            ("tsconfig.json", tsconfig),
            ("tsconfig.base.json", &base),
            ("src/main.ts", main),
            ("src/main.css", ""),
            ("node_modules/some/package.json", r#"{ "name": "some", "types": "index.d.ts" }"#),
            ("node_modules/some/index.d.ts", "export declare const some: string;\n"),
            ("node_modules/some/other.d.ts", "export declare const some: number;\n"),
        ],
    );
    expect_codes(&watched.follow("nothing", &[]), &["TS2307", "NG2008"], &["TS2322"]);

    // Files that something was looking for.
    watched.write("src/main.html", "{{ missing }}");
    expect_codes(&watched.follow("a template", &["src/main.html"]), &["TS2339"], &["NG2008"]);
    watched.write("src/main.html", "{{ name }}");
    expect_codes(&watched.follow("its text", &["src/main.html"]), &["TS2307"], &["TS2339"]);
    watched.write("src/later.ts", "export const later = 'a';\n");
    expect_codes(&watched.follow("an import", &["src/later.ts"]), &["TS2322"], &["TS2307"]);
    watched.remove("src/main.css");
    expect_codes(&watched.follow("no style", &["src/main.css"]), &["NG2008"], &[]);
    watched.write("src/main.css", "a {}");
    expect_codes(&watched.follow("the style", &["src/main.css"]), &[], &["NG2008"]);
    // One that `include` leads to, and one that it does not.
    watched.write("src/more.ts", "export const more: number = null;\n");
    watched.write("more.ts", "export const more: number = null;\n");
    let found = watched.follow("new sources", &["src/more.ts", "more.ts"]);
    assert_eq!(found.matches("TS2322").count(), 2, "{found}");
    watched.remove("src/more.ts");
    let found = watched.follow("one less", &["src/more.ts"]);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");

    // Packages.
    watched.write("node_modules/some/index.d.ts", "export declare const some: Date;\n");
    expect_codes(&watched.follow("typings", &["node_modules/some/index.d.ts"]), &["'Date'"], &[]);
    let package = r#"{ "name": "some", "types": "other.d.ts" }"#;
    watched.write("node_modules/some/package.json", package);
    let found = watched.follow("a package.json", &["node_modules/some/package.json"]);
    expect_codes(&found, &["'number'"], &["'Date'"]);

    // The configuration, which can be wrong for a moment.
    watched.write("tsconfig.base.json", base.replace("\"strict\": true", "\"strict\": false"));
    watched.write("src/later.ts", "export const later = null;\n");
    let found = watched.follow("an option", &["tsconfig.base.json", "src/later.ts"]);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");
    watched.write("tsconfig.json", &tsconfig[..40]);
    watched.write("src/later.ts", "export const later = 1;\n");
    watched.follow("half a tsconfig", &["tsconfig.json", "src/later.ts"]);
    watched.write("src/main.html", "{{ missing }}");
    watched.follow("a change in between", &["src/main.html"]);
    watched.write("tsconfig.json", tsconfig);
    expect_codes(&watched.follow("a tsconfig", &["tsconfig.json"]), &["TS2339"], &[]);
    watched.write("tsconfig.base.json", &base);
    watched.follow("the old option", &["tsconfig.base.json"]);
    let files = r#""files": ["src/later.ts"]"#;
    watched.write("tsconfig.json", tsconfig.replace(r#""include": ["src"]"#, files));
    let found = watched.follow("other files", &["tsconfig.json"]);
    expect_codes(&found, &[], &["TS2339", "TS2322"]);
    watched.write("tsconfig.json", tsconfig);
    watched.follow("the old files", &["tsconfig.json"]);

    // No text, or no file.
    watched.write("src/later.ts", b"export const later = '\xf0\x9f\x98\xff");
    watched.follow("no UTF-8", &["src/later.ts"]);
    watched.remove("src/later.ts");
    std::fs::create_dir(watched.path("src/later.ts")).unwrap();
    watched.follow("a directory with the name of a file", &["src/later.ts"]);
    std::fs::remove_dir(watched.path("src/later.ts")).unwrap();
    watched.write("src/later/index.ts", "export const later = 1;\n");
    watched.follow("a directory that an import leads to", &["src/later.ts", "src/later"]);
    std::fs::rename(watched.path("src/later"), watched.path("src/old")).unwrap();
    let found = watched.follow("another name of a directory", &["src/later", "src/old"]);
    expect_codes(&found, &["TS2307"], &[]);

    // The root of the disk is a directory too.
    let root = watched.directory.split_inclusive('/').next().unwrap().to_string();
    for (name, value, code) in [("", "null", "TS2322"), ("/", "1; missing", "TS2304")] {
        watched.write("src/later.ts", format!("export const later = {value};\n"));
        let changes = Changes { files: vec![format!("{root}{name}")], ..Changes::default() };
        expect_codes(&watched.compare("the root", &changes), &[code], &["TS2307"]);
    }

    // Nobody knows what has changed.
    watched.write("src/later.ts", "export const later = 'a';\n");
    watched.write("src/main.html", "{{ other }}");
    let changes = Changes { is_incomplete: true, ..Changes::default() };
    let found = watched.compare("changes that are not known", &changes);
    expect_codes(&found, &["TS2339", "TS2322"], &["TS2307"]);

    // Two files that import each other, and nothing at all.
    watched.write("src/later.ts", "import { Main } from './main';\nexport const later = Main;\n");
    watched.follow("a circle", &["src/later.ts"]);
    let sources = ["src/main.ts", "src/later.ts", "src/old/index.ts"];
    for name in sources {
        watched.remove(name);
    }
    watched.follow("no sources", &sources);
    watched.write("src/main.ts", main);
    expect_codes(&watched.follow("one again", &["src/main.ts"]), &["TS2307"], &[]);
}

/// The packages of these tests, and a tsconfig that uses them for all files in `src`.
pub fn tsconfig_with_packages() -> String {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oxc_angular_project/tests/fixtures/packages");
    format!(
        r#"{{ "compilerOptions": {{ "strict": true, "skipLibCheck": true, "types": [], "lib": ["es2022", "dom"],
            "module": "es2022", "moduleResolution": "bundler", "experimentalDecorators": true,
            "paths": {{ "@angular/*": ["{}/@angular/*"] }} }}, "include": ["src"],
            "angularCompilerOptions": {{ "strictTemplates": true }} }}"#,
        cases::real_path(&packages)
    )
}

/// What a decorator reads from the declarations that all files see.
#[test]
fn follows_global_declarations() {
    let main = "import { Component } from '@angular/core';
@Component({ selector: APP_SELECTOR, template: '' }) export class A {}
@Component({ selector: 'app-b', imports: [A], template: '<app-a />' }) export class B {}
";
    let tsconfig = tsconfig_with_packages();
    let files = [("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main)];
    let mut watched = Watched::new("globals", &files);
    let (first, second) = ("src/first.d.ts", "src/second.d.ts");
    let errors = ["TS2304", "NG1010", "NG8001"];

    watched.write(first, "declare const APP_SELECTOR: 'app-a';\n");
    expect_codes(&watched.follow("a global", &[first]), &[], &errors);
    watched.write(first, "declare const APP_SELECTOR: 'app-other';\n");
    expect_codes(&watched.follow("another value", &[first]), &["NG8001"], &errors[..2]);
    watched.write(second, "declare const APP_SELECTOR: 'app-a';\n");
    expect_codes(&watched.follow("the first one counts", &[second]), &["NG8001"], &errors[..2]);
    watched.write(first, "declare const OTHER: 1;\n");
    expect_codes(&watched.follow("it is in another file", &[first]), &[], &errors);
    watched.write(second, "export {};\ndeclare const APP_SELECTOR: 'app-a';\n");
    expect_codes(&watched.follow("the script is a module", &[second]), &["TS2304"], &[]);
    watched.write(second, "export {};\ndeclare global { const APP_SELECTOR: 'app-a'; }\n");
    let found = watched.follow("a type has no value there", &[second]);
    expect_codes(&found, &["NG1010"], &["TS2304"]);
    watched.write(second, "export {};\ndeclare global { const APP_SELECTOR = 'app-a'; }\n");
    expect_codes(&watched.follow("a value does", &[second]), &[], &errors);
    watched.write(first, "declare const APP_SELECTOR: 'app-first';\n");
    expect_codes(
        &watched.follow("a script comes before that", &[first]),
        &["NG8001"],
        &errors[..1],
    );
    watched.remove(first);
    expect_codes(&watched.follow("the script is gone", &[first]), &[], &errors);
    let own = format!("{main}const APP_SELECTOR = 'app-own';\n");
    watched.write("src/main.ts", own);
    let found = watched.follow("the file has its own", &["src/main.ts"]);
    expect_codes(&found, &["NG8001"], &errors[..2]);
    watched.write("src/main.ts", main);
    expect_codes(&watched.follow("and has it no more", &["src/main.ts"]), &[], &errors);
    watched.remove(second);
    expect_codes(&watched.follow("nothing declares it", &[second]), &["TS2304"], &[]);
    watched.write(first, "declare const PREFIX: 'app-';\n");
    watched.write("src/script.ts", "const APP_SELECTOR = PREFIX + 'a';\n");
    expect_codes(&watched.follow("a script", &[first, "src/script.ts"]), &[], &errors);
    watched.write(first, "declare const PREFIX: 'my-';\n");
    expect_codes(&watched.follow("a global of a global", &[first]), &["NG8001"], &errors[..2]);
}

/// Modules that a `declare module` declares, or adds something to.
#[test]
fn follows_ambient_modules() {
    let main = "import { Component } from '@angular/core';
import { NAME } from 'names';
@Component({ selector: NAME, template: '' }) export class A {}
@Component({ selector: 'app-b', imports: [A], template: '<app-a />' }) export class B {}
";
    let tsconfig = tsconfig_with_packages();
    let files = [("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main)];
    let mut watched = Watched::new("ambient", &files);
    let (first, second) = ("src/first.d.ts", "src/second.d.ts");
    let errors = ["TS2305", "TS2307", "NG1010", "NG8001"];
    let module = |name: &str, exports: &str| format!("declare module '{name}' {{ {exports} }}\n");

    watched.write(first, module("names", "export const NAME = 'app-a';"));
    expect_codes(&watched.follow("a module", &[first]), &[], &errors);
    watched.write(first, module("names", "export const NAME = 'app-other';"));
    expect_codes(&watched.follow("another value", &[first]), &["NG8001"], &errors[..3]);
    watched.write(first, "declare module 'names';\n");
    expect_codes(&watched.follow("no body", &[first]), &["NG1010"], &errors[..2]);
    watched.write(first, module("n*", "export const NAME = 'app-a';"));
    expect_codes(&watched.follow("a pattern", &[first]), &[], &errors);
    watched.write(second, module("names", "export const NAME = 'app-exact';"));
    expect_codes(&watched.follow("the name is better", &[second]), &["NG8001"], &errors[..3]);
    watched.write(second, module("na*", "export const NAME = 'app-longer';"));
    expect_codes(&watched.follow("a longer pattern", &[second]), &["NG8001"], &errors[..3]);
    watched.write(second, format!("export {{}};\n{}", module("names", "const NAME = 'app-a';")));
    watched.follow("something is added to the module", &[second]);
    watched.write(first, module("names", ""));
    expect_codes(&watched.follow("which is there now", &[first]), &[], &errors);
    watched.write(first, module("other", ""));
    expect_codes(&watched.follow("and is not", &[first]), &["TS2307"], &[]);
    watched.remove(first);
    watched.write(second, module("names", "export * from './values';"));
    watched.write("src/values.ts", "export const NAME = 'app-a';\n");
    let changed = [first, second, "src/values.ts"];
    watched.follow("exports of a file that a block cannot have", &changed);
    watched.write(second, module("names", "export * from 'more';") + &module("more", ""));
    expect_codes(&watched.follow("another module", &[second]), &["TS2305"], &[]);
    let more = module("more", "export const NAME = 'app-a';");
    watched.write(second, module("names", "export * from 'more';") + &more);
    expect_codes(&watched.follow("which has it", &[second]), &[], &errors);
    watched.write(second, format!("declare const BEFORE: 1;\n{}", module("more", "")));
    watched.write(first, module("names", "export * from 'more';") + &more);
    expect_codes(&watched.follow("in another file", &[first, second]), &[], &errors);

    // The same for a file.
    let main = main.replace("'names'", "'./values'");
    watched.write("src/main.ts", &main);
    expect_codes(&watched.follow("a file", &["src/main.ts"]), &[], &errors);
    watched.write("src/values.ts", "export const OTHER = 1;\n");
    expect_codes(&watched.follow("without it", &["src/values.ts"]), &["TS2305"], &[]);
    let added = format!("import './values';\n{}", module("./values", "const NAME = 'app-a';"));
    watched.write("src/added.ts", &added);
    expect_codes(&watched.follow("it is added", &["src/added.ts"]), &[], &errors);
    watched.write("src/added.ts", added.replace("app-a", "app-other"));
    expect_codes(&watched.follow("another one", &["src/added.ts"]), &["NG8001"], &errors[..3]);
    watched.write("src/values.ts", "export const NAME = 'app-a';\n");
    watched.follow("both have it", &["src/values.ts"]);
    watched.write("src/added.ts", added.replace("import './values';", ""));
    watched.follow("a script adds nothing to a file", &["src/added.ts"]);
    watched.remove("src/added.ts");
    expect_codes(&watched.follow("only the file has it", &["src/added.ts"]), &[], &errors);
}

/// Whether code uses a deferred import can depend on what the other file declares by its name.
#[test]
fn follows_the_namespace_of_a_deferred_class() {
    let main = "import { Component } from '@angular/core';
import { A } from './a';
// @ts-ignore
@Component({ selector: 'app-main', template: '@defer (name a) { <app-a /> }', deferredImports: { a: [A] } })
export class Main {}
// @ts-ignore
import Key = A.key;
declare module './names' { interface I { [A.name]: 1 } }
";
    let a = "import { Component } from '@angular/core';
@Component({ selector: 'app-a', template: '' }) export class A {}
";
    let names = "export const A = { name: 'a' } as const;\n";
    let files = [
        ("tsconfig.json", tsconfig_with_packages()),
        ("src/main.ts", main.to_owned()),
        ("src/a.ts", a.to_owned()),
        ("src/names.ts", names.to_owned()),
    ];
    let files = files.each_ref().map(|(path, text)| (*path, text.as_str()));
    let mut watched = Watched::new("deferred", &files);
    let used = ["NG8014"];
    watched.write("src/a.ts", format!("{a}export namespace A {{ export const key = 1; }}\n"));
    expect_codes(&watched.follow("a namespace", &["src/a.ts"]), &used, &[]);
    watched.write("src/a.ts", a);
    expect_codes(&watched.follow("without it", &["src/a.ts"]), &[], &used);
    watched.write("src/names.ts", "const A = { name: 'a' } as const;\nexport { A };\n");
    expect_codes(&watched.follow("an alias", &["src/names.ts"]), &used, &[]);
    watched.write("src/names.ts", names);
    expect_codes(&watched.follow("the name itself", &["src/names.ts"]), &[], &used);
}

/// A line that is saved before it is finished. TypeScript takes any expression for the name of a
/// module.
#[test]
fn follows_imports_while_they_are_typed() {
    let rest = "\nexport class Main { name: string = 1; }\nexport const main = b;\n";
    let text = |import: &str| format!("{import}{rest}");
    let finished = "import { b } from './b';";
    let mut watched = Watched::new(
        "imports",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/main.ts", &text(finished)),
            ("src/b.ts", "export const b = 1;\n"),
            ("src/user.ts", "import { main } from './main';\nexport const user: string = main;\n"),
        ],
    );
    for import in [
        "import",
        "import { b",
        "import { b }",
        "import { b } from",
        "import { b } from ./b",
        "import { b } from b.c",
        "import { b } from b/c",
        "import { b } from b/c;",
        "import type { b } from b.c;",
        "import b from ({});",
        "import * as b from require('./b');",
        "import { b } from `./b`;",
        "import { b } from './b",
        "import from './b';",
        "import b.c;",
        "import './b' + b;",
        "export { b } from b.c;",
        "export * from b.c;",
        "import b = require(b.c);",
        "import('./b' + b);",
    ] {
        watched.write("src/main.ts", text(import));
        watched.follow(import, &["src/main.ts"]);
        // Another change before the line is finished.
        watched.write("src/main.ts", text(import) + "// more\n");
        watched.follow(&format!("{import} (again)"), &["src/main.ts"]);
        watched.write("src/main.ts", text(finished));
        let found = watched.follow(&format!("{import} (finished)"), &["src/main.ts"]);
        assert_eq!(found.matches("TS2322").count(), 2, "{import}\n{found}");
    }
}

/// What the users of a component see of its template file: whether it is there, and its slots.
#[test]
fn follows_another_template_file() {
    let child = |url: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app-child', templateUrl: {url} }})
export class Child {{}}
"
        )
    };
    let app = "import { Component } from '@angular/core';
import { Child } from './child';
@Component({
  selector: 'app-main',
  imports: [Child],
  template: '<app-child>@if (true) { <b></b><i></i> }</app-child>{{ missing }}',
})
export class Main {}
";
    let mut watched = Watched::new(
        "templates",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/child.ts", &child("'./a.html'")),
            ("src/main.ts", app),
            ("src/a.html", ""),
            ("src/b.html", "<ng-content select=\"b\" />"),
            ("src/names.ts", "export const URL = './b.html';\n"),
        ],
    );
    let mut name = |step: &str, url: &str, there: &[&str], gone: &[&str]| {
        watched.write("src/child.ts", child(url));
        expect_codes(&watched.follow(step, &["src/child.ts"]), there, gone);
    };
    name("a file with slots", "'./b.html'", &["TS2339", "NG8011"], &["NG2008"]);
    name("one without slots", "'./a.html'", &["TS2339"], &["NG2008", "NG8011"]);
    // Whatever uses a component with an error is not checked.
    name("a file that is missing", "'./c.html'", &["NG2008"], &["TS2339", "NG8011"]);
    name("the file again", "'./a.html'", &["TS2339"], &["NG2008", "NG8011"]);
    name("a file that is missing again", "'./c.html'", &["NG2008"], &["TS2339", "NG8011"]);

    watched.write("src/c.html", "<ng-content select=\"i\" />");
    let found = watched.follow("the file is made", &["src/c.html"]);
    expect_codes(&found, &["TS2339", "NG8011"], &["NG2008"]);
    watched.remove("src/c.html");
    let found = watched.follow("and is gone", &["src/c.html"]);
    expect_codes(&found, &["NG2008"], &["TS2339", "NG8011"]);

    // The name can be a value of another file.
    let import = "import { URL } from './names';\n";
    watched.write("src/child.ts", format!("{import}{}", child("URL")));
    let found = watched.follow("a name from another file", &["src/child.ts"]);
    expect_codes(&found, &["TS2339", "NG8011"], &["NG2008"]);
    for (step, url, there, gone) in [
        ("another name there", "./a.html", "TS2339", "NG8011"),
        ("one of a missing file there", "./c.html", "NG2008", "TS2339"),
        ("the first name there", "./b.html", "NG8011", "NG2008"),
    ] {
        watched.write("src/names.ts", format!("export const URL = '{url}';\n"));
        expect_codes(&watched.follow(step, &["src/names.ts"]), &[there], &[gone]);
    }
}

/// The file of a directive has a type constructor that only the type checker sees if a template needs
/// one that its type-check file cannot declare.
#[test]
fn follows_bounds_that_cannot_be_named() {
    let directive = |bound: &str, rest: &str| {
        format!(
            "import {{ Directive, Input }} from '@angular/core';
{bound} {{ a: number }}
@Directive({{ selector: '[of]', exportAs: 'of' }})
export class Of<T extends Bound> {{ @Input() of!: T; }}
{rest}"
        )
    };
    let user = |template: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
import {{ Of }} from './of';
@Component({{ selector: 'app-main', imports: [Of], template: `{template}` }})
export class Main {{}}
"
        )
    };
    let (hidden, exported) = ("interface Bound", "export interface Bound");
    let shows = user("<p [of]=\"{ a: 1 }\" #of=\"of\"></p>{{ of.of.b }}");
    let mut watched = Watched::new(
        "bounds",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/of.ts", &directive(hidden, "")),
            ("src/main.ts", &user("{{ missing }}")),
        ],
    );
    let missing = "'missing' does not exist on type 'Main'";
    let (type_of_a, type_of_c) =
        ("on type '{ a: number; }'", "on type '{ a: number; c: number; }'");
    let mut edit = |step: &str, path: &str, text: String, there: &[&str], gone: &[&str]| {
        watched.write(path, text);
        expect_codes(&watched.follow(step, &[path]), there, gone);
    };
    let of = "src/of.ts";
    edit("a user", "src/main.ts", shows, &[type_of_a], &[missing]);
    edit("another place in the file", of, directive(hidden, "const a = 1;"), &[type_of_a], &[]);
    edit("an error at its end", of, directive(hidden, "const a = b;"), &["'b'", type_of_a], &[]);
    let error = "TS1005";
    edit("one in its syntax", of, directive(hidden, "const a = ;}"), &["TS1109"], &[type_of_a]);
    edit("an open comment", of, directive(hidden, "/* a"), &["TS1010"], &[type_of_a, error]);
    edit("no error", of, directive(hidden, "// a"), &[type_of_a], &["TS1010"]);
    edit("a bound with a name", of, directive(exported, "// a"), &[type_of_a], &[]);
    edit("one without a name", of, directive(hidden, "// a"), &[type_of_a], &[]);
    let other = user("<p [of]=\"{ a: 1, c: 2 }\" #of=\"of\"></p>{{ of.of.b }}");
    edit("another type", "src/main.ts", other, &[type_of_c], &[type_of_a]);
    edit("no user", "src/main.ts", user("{{ missing }}"), &[missing], &[type_of_c]);
}

/// Nothing in the project can see the constructors that the type checker gets.
#[test]
fn follows_modules_with_type_constructors() {
    let directive = |bound: &str| {
        format!(
            "import {{ Directive, Input }} from '@angular/core';
{bound} {{ a: number }}
@Directive({{ selector: '[of]' }})
export class Of<T extends Bound> {{ @Input() of!: T; }}
"
        )
    };
    let user = "import { Component } from '@angular/core';
import { Of } from './of';
@Component({ selector: 'app-main', imports: [Of], template: `<p [of]=\"{ a: '' }\"></p>` })
export class Main {}
";
    let module = "import * as of from './of';
export const all: { [K in keyof typeof of]: 0 } = { Of: 0 };
";
    let mut watched = Watched::new(
        "type-constructors",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/of.ts", &directive("export interface Bound")),
            ("src/main.ts", user),
            ("src/module.ts", module),
        ],
    );
    let hidden = directive("interface Bound");
    let same_name = "export * from './of';\nexport * from './other';\n";
    let other = hidden.replace("[of]", "[other]");
    // An error in the module would hide those of the templates.
    let error = &["TS2322 at", "main.ts"];
    for (step, path, text, there, gone) in [
        ("a bound without a name", "src/of.ts", hidden.as_str(), &error[..], &["TS2741"][..]),
        ("another use", "src/module.ts", &module.replace("all", "each"), error, &["TS2741"]),
        ("another class", "src/other.ts", &other, error, &["TS2308"]),
        ("both", "src/both.ts", same_name, &["member named 'Of'"], &["'_ngTypeCtor"]),
        ("a use of the class", "src/both.ts", "", error, &["TS2308"]),
        ("no other use", "src/main.ts", "export {};\n", &[], error),
    ] {
        watched.write(path, text);
        expect_codes(&watched.follow(step, &[path]), there, gone);
    }
}

/// The libraries are those of the installed TypeScript, which also decides on what packages have for
/// some versions only.
#[test]
fn follows_the_installed_typescript() {
    let main = "import { Component } from '@angular/core';
import { some } from 'some';
@Component({ selector: 'app-main', template: '{{ list.special }}' })
export class Main { list = [some]; name: boolean = some; }
";
    let mut watched = Watched::new(
        "typescript",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/main.ts", main),
            (
                "node_modules/some/package.json",
                r#"{ "types": "new.d.ts", "typesVersions": { "<=5.7.2": { "*": ["old.d.ts"] } } }"#,
            ),
            ("node_modules/some/new.d.ts", "export declare const some: string;\n"),
            ("node_modules/some/old.d.ts", "export declare const some: number;\n"),
        ],
    );
    let found = watched.follow("the libraries of the checker", &[]);
    expect_codes(&found, &["TS2339", "Type 'string' is not assignable"], &["TS2318"]);

    let package = |version: &str| format!(r#"{{ "version": "{version}" }}"#);
    let (manifest, library) =
        ("node_modules/typescript/package.json", "node_modules/typescript/lib/lib.es2022.d.ts");
    let types = "interface Boolean {} interface CallableFunction {} interface Function {}
interface IArguments {} interface NewableFunction {} interface Number {} interface Object {}
interface RegExp {} interface String {}
interface Array<T> { [index: number]: T; special: T }
";
    watched.write("node_modules/typescript/lib/lib.d.ts", "");
    watched.write("node_modules/typescript/lib/lib.dom.d.ts", "");
    watched.write(library, types);
    watched.write(manifest, package("5.7.3"));
    let found = watched.follow("the libraries of TypeScript 5.7.3", &["node_modules/typescript"]);
    expect_codes(&found, &["Type 'string' is not assignable"], &["TS2339", "TS2318"]);
    watched.write(library, types.replace("special", "other"));
    let found = watched.follow("a library", &[library]);
    expect_codes(&found, &["TS2339", "Type 'string' is not assignable"], &["TS2318"]);
    watched.write(library, types);
    watched.follow("the library again", &[library]);

    // The same files, but for another version.
    watched.write(manifest, package("5.7.2"));
    let found = watched.follow("TypeScript 5.7.2", &[manifest]);
    expect_codes(&found, &["Type 'number' is not assignable"], &["TS2339", "TS2318"]);
    watched.write(manifest, package("7.0.2"));
    let found = watched.follow("TypeScript 7", &[manifest]);
    expect_codes(&found, &["TS2339", "Type 'string' is not assignable"], &["TS2318"]);
}

/// A tsconfig is all that it extends, too. Some options only decide on errors, so that a program with
/// other ones has the same options.
#[test]
fn follows_tsconfigs_that_are_extended() {
    let base = |options: &str| {
        format!(
            r#"{{ "compilerOptions": {{ "types": [], "lib": ["es2022"], "module": "es2022",
                "moduleResolution": "bundler"{options} }} }}"#
        )
    };
    let extends = |path: &str| format!(r#"{{ "extends": "{path}", "include": ["src"] }}"#);
    let mut watched = Watched::new(
        "extended",
        &[
            ("tsconfig.json", &extends("./conf/base")),
            ("conf/base.json", r#"{ "extends": "shared/base" }"#),
            ("node_modules/shared/package.json", r#"{ "name": "shared" }"#),
            ("node_modules/shared/base.json", &base("")),
            ("src/main.ts", "export const a: string = 1;\n"),
        ],
    );
    let shared = "node_modules/shared/base.json";
    for (options, codes) in [
        (r#""baseUrl": ".""#, &["TS5101"][..]),
        (r#""baseUrl": ".", "ignoreDeprecations": "6.0""#, &[]),
        (r#""baseUrl": ".", "ignoreDeprecations": "4.0""#, &["TS5101", "TS5103"]),
        (r#""downlevelIteration": true"#, &["TS5101"]),
        (r#""esModuleInterop": false, "alwaysStrict": false"#, &["TS5107"]),
        (r#""keyofStringsOnly": true"#, &["TS5102"]),
        (r#""keyofStringsOnly": false"#, &[]),
        (r#""outFile": "out.js""#, &["TS5101", "TS6082"]),
        (r#""module": "none""#, &["TS5107"]),
        (r#""rootDir": "../..""#, &[]),
        (r#""unknown": 1"#, &["TS5023"]),
    ] {
        watched.write(shared, base(&format!(", {options}")));
        let found = watched.follow(options, &[shared]);
        expect_codes(&found, codes, &[]);
        assert_eq!(codes.is_empty(), !found.contains("TS5"), "{options}\n{found}");
        watched.write(shared, base(""));
        expect_codes(&watched.follow("without it", &[shared]), &["TS2322"], &["TS5"]);
    }

    // The files on the way, each by itself and by a directory that it is in.
    for name in ["conf/base.json", "conf", shared, "node_modules/shared", "node_modules"] {
        std::fs::rename(watched.path(name), watched.path("away")).unwrap();
        expect_codes(&watched.follow(name, &[name]), &["TS"], &["TS2322"]);
        std::fs::rename(watched.path("away"), watched.path(name)).unwrap();
        expect_codes(&watched.follow("it comes back", &[name]), &["TS2322"], &["TS5"]);
    }
    // A name without an extension comes first, and so does a directory that is nearer.
    watched
        .write("conf/base", r#"{ "extends": "./base.json", "compilerOptions": { "out": "x" } }"#);
    expect_codes(&watched.follow("another file", &["conf/base"]), &["TS5102"], &[]);
    watched.write("conf/base", r#"{ "extends": "./base.json" }"#);
    expect_codes(&watched.follow("its text", &["conf/base"]), &["TS2322"], &["TS5"]);
    watched.remove("conf/base");
    expect_codes(&watched.follow("it is gone", &["conf/base"]), &["TS2322"], &["TS5"]);
    watched.write("conf/node_modules/shared/base.json", base(r#", "baseUrl": ".""#));
    let found = watched.follow("a nearer package", &["conf/node_modules"]);
    expect_codes(&found, &["TS5101"], &[]);
}

/// The error for an import without an extension names a file that the import does not lead to.
#[test]
fn follows_hints_for_extensions() {
    let tsconfig = r#"{ "compilerOptions": { "module": "nodenext", "types": [], "strict": true },
        "include": ["*.ts"] }"#;
    let mut watched = Watched::new(
        "hints",
        &[
            ("package.json", r#"{ "type": "module" }"#),
            ("tsconfig.json", tsconfig),
            ("a.ts", "import { b } from './b';\nimport { d } from './c/d';\nexport {};\n"),
        ],
    );
    let hints = [("b.mts", "./b.mjs"), ("b.cts", "./b.cjs"), ("c/d.json", "./c/d.json")];
    for (index, (name, hint)) in hints.into_iter().enumerate() {
        // After it, the file system is asked for everything again.
        let other = format!("other{index}.ts");
        watched.write(&other, "");
        watched.follow("a file that is nothing to it", &[&other]);
        watched.write(name, "{}");
        expect_codes(&watched.follow(name, &[name]), &["TS2835", hint], &[]);
        watched.remove(name);
        expect_codes(&watched.follow("it is gone", &[name]), &["TS2834"], &["TS2835", hint]);
    }
}

/// Errors in the options end the compilation, so that nothing else is known when a file goes.
#[test]
fn follows_errors_of_options() {
    let config = r#"{ "compilerOptions": { "rootDir": "in", "types": [], "lib": ["es2022"] } }"#;
    let overlay = Overlay::in_memory();
    overlay.set("/project/tsconfig.json", config);
    overlay.set("/project/other/main.ts", "export {};\n");
    let project = "/project/tsconfig.json";
    let mut program = Some(open(&overlay, project, &cases::one_checker()));
    let mut change = |path: &str, text: Option<&str>| -> Vec<i32> {
        let texts = vec![(path.to_string(), text.map(Arc::from))];
        let changes = Changes { texts, ..Changes::default() };
        let updated = program.take().unwrap().update(&changes);
        program.insert(updated).stages().gather().iter().map(|diagnostic| diagnostic.code).collect()
    };
    let main = "/project/in/main.ts";
    assert_eq!(change(main, Some("export const a: string = 1;\n")), [6059]);
    assert_eq!(change(main, Some("export const a: string = 2;\n")), [6059]);
    assert_eq!(change("/project/other/main.ts", None), [2322]);
    assert_eq!(change("/project/in/more.ts", Some("import '../other/more';\n")), [2322, 2882]);
    // For the file, and for its type-check file, which ngtsc has for each source.
    let more = "/project/other/more.ts";
    assert_eq!(change(more, Some("// @ts-nocheck\nexport {};\n")), [2322, 6059]);
    assert_eq!(change(more, Some("export {};\n")), [2322, 6059, 6059]);
}

/// Such an error points to an import, and to the others that lead to the same file.
#[test]
fn follows_reasons_of_files() {
    let options = r#""rootDir": "in", "strict": true, "types": [], "lib": ["es2022"]"#;
    let tsconfig = format!(r#"{{ "compilerOptions": {{ {options} }}, "include": ["in"] }}"#);
    let import = "import { a } from '../out/a';";
    let body = "\nexport const b: string = a;\n";
    let first = format!("{import}{body}");
    let files = [
        ("tsconfig.json", tsconfig.as_str()),
        ("out/a.ts", "export const a = '';\n"),
        ("in/first.ts", &first),
        ("in/second.ts", &first),
    ];
    let mut watched = Watched::new("reasons", &files);
    let mut follow = |step: &str, text: String| {
        watched.write("in/first.ts", text);
        watched.follow(step, &["in/first.ts"])
    };
    let error = &["TS6059"];
    expect_codes(&follow("on the line", format!("{import} // Why?{body}")), error, &[]);
    expect_codes(&follow("after it", format!("{import}{body}\n\n{body}")), error, &[]);
    expect_codes(&follow("before it", format!("// \u{1f600}\n{import}{body}")), error, &[]);
    expect_codes(&follow("a hidden one", format!("// @ts-ignore\n{import}{body}")), &[], &[]);
    expect_codes(&follow("a hidden one", format!("// @ts-ignore\n{import}\n{body}")), &[], &[]);
    expect_codes(&follow("not hidden", format!("{import} // @ts-ignore\n{body}")), error, &[]);
    expect_codes(&follow("again", format!("{import} // @ts-ignore\n\n{body}")), error, &[]);
}

/// Whether a source imports a file decides where the error about its place is. The type-check file of
/// a component there does not count.
#[test]
fn follows_root_files_at_a_wrong_place() {
    let component = |template: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app-out', template: '{template}' }})
export class Out {{ a = 1; }}
"
        )
    };
    let options = r#""compilerOptions": { "rootDir": "src", "#;
    let tsconfig = tsconfig_with_packages().replacen(r#""compilerOptions": {"#, options, 1);
    let files = [
        ("tsconfig.json", tsconfig.replace(r#"["src"]"#, r#"["src", "out"]"#)),
        ("src/main.ts", "export {};\n".to_string()),
        ("out/out.ts", component("{{ a }}")),
    ];
    let files = files.each_ref().map(|(name, text)| (*name, text.as_str()));
    let mut watched = Watched::new("root-files", &files);
    let mut follow = |step: &str, name: &str, text: &str| {
        watched.write(name, text);
        watched.follow(step, &[name])
    };
    // What is said of the source, and of its type-check file.
    let errors = |found: &str| {
        let options = found.split("## Syntactic").next().unwrap();
        (options.contains("TS6059"), found.contains("out.ngtypecheck.ts' is not under"))
    };
    let is_global = |found: &str| errors(found).0;
    let import = "import '../out/out';\n";
    assert!(is_global(&follow("a template", "out/out.ts", &component("{{ b }}"))));
    assert!(is_global(&follow("no component", "out/out.ts", "export {};\n")));
    assert!(!is_global(&follow("an import", "src/main.ts", import)));
    let found = follow("a component", "out/out.ts", &component("{{ a }}"));
    assert_eq!(errors(&found), (false, true), "{found}");
    assert!(is_global(&follow("no import", "src/main.ts", "export {};\n")));
}

/// The watcher knows a file by its own path, and the program by that of a symbolic link.
#[test]
#[cfg(unix)]
fn follows_links() {
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022"],
        "moduleResolution": "bundler", "module": "es2022", "preserveSymlinks": true }, "files": ["src/main.ts"] }"#;
    let link = |watched: &Watched, to: &str, name: &str| {
        std::os::unix::fs::symlink(watched.path(to), watched.path(name)).unwrap();
    };
    let text = "import { a } from './linked';\nimport { b } from './links/b';\n\
                export const x: string = a;\nexport const y: string = b;\n";
    let files = [("tsconfig.json", tsconfig), ("src/main.ts", text)];
    let mut watched = Watched::new("links", &files);
    watched.write("shared/a.ts", "export const a = 1;\n");
    watched.write("shared/parts/b.ts", "export const b = '';\n");
    link(&watched, "shared/a.ts", "src/linked.ts");
    link(&watched, "shared/parts", "src/links");
    let found = watched.follow("links", &["src/linked.ts", "src/links"]);
    expect_codes(&found, &["TS2322"], &["TS2307"]);
    watched.write("shared/a.ts", "export const a = '';\n");
    expect_codes(&watched.follow("a linked file", &["shared/a.ts"]), &[], &["TS2322"]);
    watched.write("shared/parts/b.ts", "export const b = 1;\n");
    let found = watched.follow("a file in a linked directory", &["shared/parts/b.ts"]);
    expect_codes(&found, &["TS2322"], &[]);
    watched.remove("shared/a.ts");
    let found = watched.follow("a link to nowhere", &["shared/a.ts"]);
    expect_codes(&found, &["TS2307"], &[]);
    watched.write("shared/a.ts", "export const a = 2;\n");
    let found = watched.follow("the file of the link again", &["shared/a.ts"]);
    assert_eq!(found.matches("TS2322").count(), 2, "{found}");
    // One that cannot be read.
    watched.remove("shared/a.ts");
    link(&watched, "shared/a.ts", "shared/a.ts");
    let found = watched.follow("a link to itself", &["shared/a.ts"]);
    expect_codes(&found, &["TS2307"], &[]);
    watched.remove("shared/a.ts");
    // Where another package leads, which is only known by the path of a link.
    watched.write("shared/some/package.json", r#"{ "name": "some", "types": "a.d.ts" }"#);
    watched.write("shared/some/a.d.ts", "export declare const some: string;\n");
    watched.write("shared/some/b.d.ts", "export declare const some: number;\n");
    std::fs::create_dir(watched.path("node_modules")).unwrap();
    link(&watched, "shared/some", "node_modules/some");
    watched.write(
        "src/main.ts",
        format!("{text}import {{ some }} from 'some';\nexport const z: string = some;\n"),
    );
    let found = watched.follow("a linked package", &["src/main.ts", "node_modules/some"]);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");
    watched.write("shared/some/package.json", r#"{ "name": "some", "types": "b.d.ts" }"#);
    let found = watched.follow("its package.json", &["shared/some/package.json"]);
    assert_eq!(found.matches("TS2322").count(), 2, "{found}");
    watched.write("src/main.ts", text);
    watched.follow("no package", &["src/main.ts"]);
    // The other way round, without `preserveSymlinks`.
    watched.write("tsconfig.json", tsconfig.replace(": true }, \"files", ": false }, \"files"));
    watched.follow("paths of the files", &["tsconfig.json"]);
    watched.write("shared/a.ts", "export const a = '';\n");
    let found = watched.follow("a file by its own path", &["shared/a.ts"]);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");
}

/// ngtsc reads the configuration in a linked package by the path of the link, and what that extends
/// and includes starts there.
#[test]
#[cfg(unix)]
fn follows_a_configuration_in_a_linked_package() {
    let link = |watched: &Watched, to: &str, name: &str| {
        std::os::unix::fs::symlink(watched.path(to), watched.path(name)).unwrap();
    };
    let base = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022"],
        "moduleResolution": "bundler", "module": "es2022" } }"#;
    let files = [
        ("tsconfig.json", r#"{ "extends": "@linked/config/tsconfig.json" }"#),
        ("packages/config/package.json", r#"{ "name": "@linked/config" }"#),
        ("packages/config/tsconfig.json", r#"{ "extends": "../base/x.json", "include": ["src"] }"#),
        ("packages/config/src/main.ts", "export const x: string = 1;\n"),
        ("packages/base/x.json", base),
    ];
    let mut watched = Watched::new("linked", &files);
    let missing = "'@linked/config/tsconfig.json' not found";
    let found = watched.follow("no link", &["tsconfig.json"]);
    assert!(found.contains(missing), "{found}");
    std::fs::create_dir_all(watched.path("node_modules/@linked")).unwrap();
    link(&watched, "packages/config", "node_modules/@linked/config");
    let found = watched.follow("a link", &["node_modules/@linked/config"]);
    let not_there = "Cannot read file '";
    let base_path = watched.path("node_modules/@linked/base/x.json");
    assert!(found.contains(&format!("{not_there}{base_path}'")), "{found}");
    link(&watched, "packages/base", "node_modules/@linked/base");
    let found = watched.follow("a link beside it", &["node_modules/@linked/base"]);
    expect_codes(&found, &["TS2322"], &["TS5012", "TS6053"]);
    let file = watched.path("node_modules/@linked/config/src/main.ts");
    assert!(found.contains(&file) && !found.contains("/packages/config/src/main.ts"), "{found}");
    watched.write("packages/base/x.json", base.replace("true", "false"));
    watched.write("packages/config/src/main.ts", "export const x: string = null;\n");
    let changed = ["packages/base/x.json", "packages/config/src/main.ts"];
    expect_codes(&watched.follow("by their own paths", &changed), &[], &["TS2322"]);
}

/// A file is in the program twice if a link leads to its directory, or to itself. Whoever tells of a
/// change only names one of them.
#[test]
#[cfg(unix)]
fn follows_files_with_two_names() {
    let link = |watched: &Watched, to: &str, name: &str| {
        std::os::unix::fs::symlink(watched.path(to), watched.path(name)).unwrap();
    };
    let class = |body: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app-main', templateUrl: './main.html' }})
export class Main {{ {body} }}
"
        )
    };
    let options = r#"{ "compilerOptions": { "ignoreDeprecations": "6.0" } }"#;
    let tsconfig = tsconfig_with_packages().replacen('{', r#"{ "extends": "./conf/base","#, 1);
    let mut watched = Watched::new(
        "names",
        &[
            ("tsconfig.json", &tsconfig),
            ("shared/conf/base.json", options),
            ("src/a/main.ts", &class("name = '';")),
            ("src/a/main.html", "{{ name }}"),
            ("src/a/value.ts", "export const value = 1;\n"),
            // `include` leads to each directory once.
            ("src/main.ts", "import './b/main';\nimport './b/value';\n"),
        ],
    );
    link(&watched, "shared/conf", "conf");
    link(&watched, "src/a", "src/b");
    link(&watched, "src/a/value.ts", "src/other.ts");
    watched.follow("the links", &["conf", "src/b", "src/other.ts"]);
    // The first change that a program is told of is that the file is gone.
    for name in ["src/a/value.ts", "src/a/main.html", "src/other.ts"] {
        let program = open(&watched.overlay, &watched.directory, &cases::one_checker());
        watched.program = Some(program);
        std::fs::rename(watched.path(name), watched.path("away")).unwrap();
        watched.follow("one less at first", &[name]);
        std::fs::rename(watched.path("away"), watched.path(name)).unwrap();
        watched.follow("the first one again", &[name]);
    }
    let mut expect = |step: &str, name: &str, text: Option<&str>, code: &str, count: usize| {
        match text {
            Some(text) => watched.write(name, text),
            None => watched.remove(name),
        }
        let found = watched.follow(step, &[name]);
        assert_eq!(found.matches(code).count(), count, "{step}\n{found}");
    };
    let wrong = "export const value: string = 1;\n";
    expect("a source", "src/a/value.ts", Some(wrong), "TS2322", 3);
    expect("its text again", "src/b/value.ts", Some("export const value = 1;\n"), "TS2322", 0);
    expect("by another name", "src/other.ts", Some(wrong), "TS2322", 3);
    expect("a class", "src/a/main.ts", Some(&class("other = '';")), "TS2339", 2);
    expect("a template", "src/a/main.html", Some("{{ other }}"), "TS2339", 0);
    expect("a template by the link", "src/b/main.html", Some("{{ name }}"), "TS2339", 2);
    expect("no template", "src/a/main.html", None, "NG2008", 2);
    expect("the template again", "src/a/main.html", Some("{{ other }}"), "NG2008", 0);
    expect("one less", "src/a/value.ts", None, "TS2322", 0);
    expect("one more", "src/a/value.ts", Some(wrong), "TS2322", 3);

    // Whole directories.
    std::fs::rename(watched.path("src/a"), watched.path("away")).unwrap();
    expect_codes(&watched.follow("no directory", &["src/a"]), &["TS2882"], &[]);
    watched.write("away/value.ts", "export const value = null! as Missing;\n");
    std::fs::rename(watched.path("away"), watched.path("src/a")).unwrap();
    let found = watched.follow("the directory again", &["src/a"]);
    assert_eq!(found.matches("TS2304").count(), 3, "{found}");
    // The tsconfig that it extends is behind a link, too.
    std::fs::rename(watched.path("shared/conf"), watched.path("shared/away")).unwrap();
    expect_codes(&watched.follow("no tsconfig", &["shared/conf"]), &["TS6053"], &[]);
    std::fs::rename(watched.path("shared/away"), watched.path("shared/conf")).unwrap();
    expect_codes(&watched.follow("a tsconfig", &["shared/conf"]), &["TS2304"], &[]);
}

/// Links that are there before what they lead to, as those to the output of a library that is not
/// built yet. Whoever tells of a file only knows its own path.
#[test]
#[cfg(unix)]
fn follows_links_to_missing_directories() {
    let main = "/// <reference types=\"referenced\" />
import { Component } from '@angular/core';
import { a } from 'whole';
import { b } from '@scope/one';
import { c } from '@linked/one';
import { d } from 'part/sub';
import { e } from 'twice';
import { f } from '@types-only/one';
@Component({ selector: 'app-main', template: '', styleUrls: ['./styles/a.css', './one.css'] })
export class Main { all = [a, b, c, d, e, f, listed]; }
";
    let tsconfig = tsconfig_with_packages()
        .replace("\"types\": []", "\"types\": [\"*\", \"rooted\"], \"typeRoots\": [\"roots\"]");
    let files = [
        ("tsconfig.json", tsconfig.as_str()),
        ("src/main.ts", main),
        ("libs/part/package.json", "{ \"name\": \"part\" }"),
        ("node_modules/@types/readme", ""),
        ("node_modules/@scope/readme", ""),
    ];
    let mut watched = Watched::new("missing", &files);
    let links = [
        ("dist/whole", "node_modules/whole"),
        ("dist/scoped", "node_modules/@scope/one"),
        ("dist/linked", "node_modules/@linked"),
        ("libs/part", "node_modules/part"),
        ("twice", "node_modules/twice"),
        ("dist/twice", "twice"),
        ("dist/types", "node_modules/@types/types-only__one"),
        ("dist/roots", "roots"),
        ("dist/styles", "src/styles"),
        ("dist/style/one.css", "src/one.css"),
    ];
    for (to, name) in links {
        std::os::unix::fs::symlink(watched.path(to), watched.path(name)).unwrap();
    }
    let names = links.map(|(_, name)| name);
    expect_codes(&watched.follow("the links", &names), &["TS2307", "TS2688", "NG2008"], &[]);
    for (library, files, error) in [
        ("whole", &["dist/whole/package.json", "dist/whole/a.d.ts"][..], "'whole'"),
        ("a scoped package", &["dist/scoped/index.d.ts"], "'@scope/one'"),
        ("a scope", &["dist/linked/one/index.d.ts"], "'@linked/one'"),
        ("a part of a package", &["libs/part/sub/index.d.ts"], "'part/sub'"),
        ("a link to a link", &["dist/twice/index.d.ts"], "'twice'"),
        ("types of a package", &["dist/types/index.d.ts"], "'@types-only/one'"),
        ("a root of types", &["dist/roots/rooted/index.d.ts"], "for 'rooted'"),
        ("types of a reference", &["dist/roots/referenced/index.d.ts"], "for 'referenced'"),
        ("types that are listed", &["dist/roots/listed/index.d.ts"], "'listed'"),
        ("styles", &["dist/styles/a.css"], "'./styles/a.css'"),
        ("a style", &["dist/style/one.css"], "'./one.css'"),
    ] {
        for step in ["comes", "is there again"] {
            for name in files {
                let text = match name.rsplit_once('.') {
                    Some((_, "json")) => "{ \"name\": \"whole\", \"types\": \"./a.d.ts\" }",
                    Some((_, "css")) => "",
                    _ if name.contains("listed") => "declare const listed: number;",
                    _ => "export const a = 1, b = 1, c = 1, d = 1, e = 1, f = 1;",
                };
                watched.write(name, text);
            }
            let found = watched.follow(&format!("{library} {step}"), files);
            expect_codes(&found, &[], &[error]);
            if step == "comes" {
                std::fs::remove_dir_all(Path::new(&watched.path(files[0])).parent().unwrap())
                    .unwrap();
                let found = watched.follow(&format!("{library} is gone"), files);
                expect_codes(&found, &[error], &[]);
            }
        }
    }
}

/// Directories that go without a file that the program knows by its path in them.
#[test]
#[cfg(unix)]
fn follows_directories_with_links_that_are_gone() {
    let exports =
        r#"{ "exports": { ".": { "types": "./missing.d.ts", "default": "./index.js" } } }"#;
    let main = "import { one } from '@scope/one';
import { two } from 'two';
import { three } from 'three.js';
export const all = [one, two, three];
";
    let tsconfig = tsconfig_with_packages().replace("\"types\": []", "\"types\": [\"*\"]");
    let mut watched = Watched::new(
        "gone",
        &[
            ("tsconfig.json", &tsconfig),
            ("src/main.ts", main),
            ("libs/one/package.json", r#"{ "exports": "./index.js" }"#),
            ("libs/one/index.d.ts", "export declare const one: number;\n"),
            // Nothing that it exports is there.
            ("libs/two/package.json", exports),
            ("libs/three.js/package.json", exports),
            ("libs/styles/index.css", ""),
        ],
    );
    let links = [
        ("libs/one", "node_modules/@scope/one"),
        ("libs/two", "node_modules/two"),
        ("libs/three.js", "node_modules/three.js"),
        ("libs/styles", "node_modules/@types/styles"),
    ];
    for (to, name) in links {
        let name = watched.path(name);
        std::fs::create_dir_all(Path::new(&name).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(watched.path(to), name).unwrap();
    }
    let found = watched.follow("the links", &["node_modules"]);
    expect_codes(&found, &["'two'", "'three.js'", "TS2688"], &["'@scope/one'"]);

    std::fs::remove_dir_all(watched.path("node_modules/@scope")).unwrap();
    let found = watched.follow("no directory of links", &["node_modules/@scope"]);
    expect_codes(&found, &["'@scope/one'"], &[]);
    std::fs::remove_dir_all(watched.path("libs/styles")).unwrap();
    expect_codes(&watched.follow("no types", &["libs/styles"]), &[], &["TS2688"]);
    for (name, directory) in [("two", "libs/two"), ("three", "libs/three.js")] {
        std::fs::remove_dir_all(watched.path(directory)).unwrap();
        watched.follow("no package", &[directory]);
        let index = format!("{directory}/index.ts");
        watched.write(&index, format!("export const {name} = 1;\n"));
        let found = watched.follow("another package", &[&index]);
        expect_codes(&found, &["TS2307"], &[&format!("'{directory}'").replace("libs/", "")]);
    }
}

/// A file that is there, but cannot be read, and then is gone.
#[test]
#[cfg(target_os = "linux")]
fn follows_files_that_cannot_be_read() {
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022"] }, "include": ["src"] }"#;
    let main = "export const main: string = 1;\n";
    let files = [("tsconfig.json", tsconfig), ("src/main.ts", main), ("src/other.ts", main)];
    let mut watched = Watched::new("unreadable", &files);
    let unreadable = |watched: &Watched, name: &str| {
        watched.remove(name);
        // Nobody may read there, whatever the rights of a user are.
        std::os::unix::fs::symlink("/proc/self/mem", watched.path(name)).unwrap();
    };
    unreadable(&watched, "src/other.ts");
    let found = watched.follow("no text", &["src/other.ts"]);
    expect_codes(&found, &["TS6053"], &[]);
    watched.remove("src/other.ts");
    let found = watched.follow("no file", &["src/other.ts"]);
    expect_codes(&found, &["TS2322"], &["TS6053"]);
    // One that never had a text.
    std::os::unix::fs::symlink("/proc/self/mem", watched.path("src/new.ts")).unwrap();
    let found = watched.follow("a new one without a text", &["src/new.ts"]);
    expect_codes(&found, &["TS6053"], &[]);
    watched.remove("src/new.ts");
    let found = watched.follow("no such file", &["src/new.ts"]);
    expect_codes(&found, &["TS2322"], &["TS6053"]);
    unreadable(&watched, "src/main.ts");
    expect_codes(&watched.follow("no text", &["src/main.ts"]), &["TS6053"], &["TS2322"]);
    watched.remove("src/main.ts");
    watched.write("src/main.ts", main);
    expect_codes(&watched.follow("a text", &["src/main.ts"]), &["TS2322"], &["TS6053"]);
}

/// Whoever runs this, nobody may read there. If it is not there, the link leads to no file.
#[test]
#[cfg(target_os = "linux")]
fn follows_styles_that_cannot_be_read() {
    let main = "import { Component } from '@angular/core';
@Component({ selector: 'app-main', template: '', styleUrl: './main.css' })
export class Main {}
";
    let tsconfig = tsconfig_with_packages();
    let files = [("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main), ("src/main.css", "")];
    let mut watched = Watched::new("unreadable-style", &files);
    for _ in 0..2 {
        watched.remove("src/main.css");
        let unreadable = "/proc/sys/vm/compact_memory";
        std::os::unix::fs::symlink(unreadable, watched.path("src/main.css")).unwrap();
        expect_codes(&watched.follow("no text", &["src/main.css"]), &["NG2008"], &[]);
        watched.remove("src/main.css");
        expect_codes(&watched.follow("no file", &["src/main.css"]), &["NG2008"], &[]);
        watched.write("src/main.css", "a {}");
        expect_codes(&watched.follow("a text", &["src/main.css"]), &[], &["NG2008"]);
    }
}

/// A directory with nothing but styles in it.
#[test]
fn follows_directories_of_styles() {
    let main = "import { Component } from '@angular/core';
@Component({ selector: 'app-main', template: '', styleUrl: './styles/main.css' })
export class Main {}
";
    let tsconfig = tsconfig_with_packages();
    let mut watched =
        Watched::new("styles", &[("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main)]);
    for _ in 0..2 {
        watched.write("src/styles/main.css", "a {}");
        expect_codes(&watched.follow("a directory", &["src/styles"]), &[], &["NG2008"]);
        std::fs::remove_dir_all(watched.path("src/styles")).unwrap();
        expect_codes(&watched.follow("no directory", &["src/styles"]), &["NG2008"], &[]);
    }
}

/// Files that `files` names, and that no program can have.
#[test]
fn follows_files_that_are_only_listed() {
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022"], "resolveJsonModule": false },
        "files": ["main.ts", "a.txt", "b.js", "c.json"] }"#;
    let files = [("tsconfig.json", tsconfig), ("main.ts", "export const main: string = 1;\n")];
    let mut watched = Watched::new("listed", &files);
    for name in ["a.txt", "b.js", "c.json"] {
        watched.write(name, "");
        watched.follow(name, &[name]);
        watched.remove(name);
        watched.follow(&format!("no {name}"), &[name]);
        watched.write(name, "1");
        watched.follow(&format!("{name} again"), &[name]);
    }
}

/// A package of the workspace that `node_modules` has a link to. Its files are sources, but for
/// TypeScript they are not those of the project.
#[test]
#[cfg(unix)]
fn follows_components_of_linked_packages() {
    let tsconfig = tsconfig_with_packages();
    let project = |options: &str| {
        let options = format!("\"compilerOptions\": {{ {options},");
        tsconfig.replace("\"compilerOptions\": {", &options).replace("\"src\"]", "\"app\"]")
    };
    let main = |from: &str, more: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
import {{ Lib }} from '{from}';
{more}@Component({{ selector: 'app-main', imports: [Lib], template: '<lib-lib [a]=\"1\" />' }})
export class Main {{ lib = new Lib(); }}
"
        )
    };
    let lib = "import { Component, Input } from '@angular/core';
import { Part } from './part';
@Component({ selector: 'lib-lib', imports: [Part], template: '<lib-part />{{ missing }}' })
export class Lib { @Input() a!: string; }
";
    let part = "import { Component } from '@angular/core';
@Component({ selector: 'lib-part', template: '{{ missing }}' })
export class Part {}
";
    let mut watched = Watched::new(
        "workspace",
        &[
            ("tsconfig.json", &project("\"rootDir\": \"app\"")),
            ("app/main.ts", &main("lib", "")),
            ("lib/package.json", r#"{ "name": "lib", "types": "index.ts" }"#),
            ("lib/index.ts", "export * from './lib';\n"),
            ("lib/lib.ts", lib),
            ("lib/part.ts", part),
        ],
    );
    let modules = watched.path("node_modules");
    std::fs::create_dir(modules).unwrap();
    std::os::unix::fs::symlink(watched.path("lib"), watched.path("node_modules/lib")).unwrap();
    let found = watched.follow("a link", &["node_modules/lib"]);
    assert_eq!(found.matches("TS2339").count(), 2, "{found}");
    expect_codes(&found, &["TS2322"], &["TS6059", "TS6307"]);

    // They are if a file of the project says where they are.
    watched.write("app/main.ts", main("lib", "import '../lib/part';\n"));
    let found = watched.follow("an import of one of them", &["app/main.ts"]);
    assert_eq!(found.matches("TS6059").count(), 2, "{found}");
    expect_codes(&found, &["lib/part.ts' is not"], &["lib/lib.ts' is not"]);
    watched.write("app/main.ts", main("../lib", ""));
    let found = watched.follow("no package", &["app/main.ts"]);
    assert_eq!(found.matches("TS6059").count(), 6, "{found}");
    watched.write("app/main.ts", main("lib", ""));
    let found = watched.follow("the package", &["app/main.ts"]);
    expect_codes(&found, &["TS2339"], &["TS6059"]);

    watched.write("tsconfig.json", project("\"composite\": true"));
    let found = watched.follow("a composite project", &["tsconfig.json"]);
    expect_codes(&found, &["TS2339"], &["TS6059", "TS6307"]);
}

/// TypeScript takes the files of two packages with the same name and version for one, so that a class
/// of theirs is one, too.
#[test]
fn knows_a_package_in_two_places_once() {
    let package = |name: &str| {
        format!(r#"{{ "name": "{name}", "version": "1.0.0", "types": "index.d.ts" }}"#)
    };
    let part = |input: &str| {
        format!(
            "import * as i0 from '@angular/core';
export declare class Part {{
  {input}: string;
  static ɵcmp: i0.ɵɵComponentDeclaration<Part, 'lib-part', never, {{ {input}: '{input}' }}, {{}}, never, never, true>;
}}
"
        )
    };
    let main = "import { Component } from '@angular/core';
import { Part } from 'part';
import { PartModule } from 'other';
@Component({ selector: 'app-main', imports: [PartModule, Part], template: '<lib-part [name]=\"1\" />' })
export class Main {}
";
    let other = "import * as i0 from '@angular/core';
import { Part } from 'part';
export declare class PartModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<PartModule, never, [typeof Part], [typeof Part]>;
}
";
    let copies =
        ["node_modules/part/index.d.ts", "node_modules/other/node_modules/part/index.d.ts"];
    let mut watched = Watched::new(
        "copies",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("src/main.ts", main),
            ("node_modules/part/package.json", &package("part")),
            (copies[0], &part("name")),
            ("node_modules/other/package.json", &package("other")),
            ("node_modules/other/index.d.ts", other),
            ("node_modules/other/node_modules/part/package.json", &package("part")),
            (copies[1], &part("name")),
        ],
    );
    let found = watched.follow("one component", &[]);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");
    expect_codes(&found, &[], &["NG8023"]);
    for copy in copies {
        watched.write(copy, part("title"));
    }
    expect_codes(&watched.follow("another input", &copies), &["NG8002"], &["TS2322", "NG8023"]);
}

/// The type-check file has the same name for both.
#[test]
fn follows_a_source_with_another_extension() {
    let main = "import { Component } from '@angular/core';
@Component({ selector: 'app-main', template: '{{ missing }}' })
export class Main {}
";
    let tsconfig = tsconfig_with_packages();
    let files = [("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main)];
    let mut watched = Watched::new("extension", &files);
    for (from, to) in [("src/main.ts", "src/main.tsx"), ("src/main.tsx", "src/main.ts")] {
        std::fs::rename(watched.path(from), watched.path(to)).unwrap();
        let found = watched.follow(to, &[from, to]);
        expect_codes(&found, &["TS2339"], &["TS6053"]);
    }
}

/// Files that import something whose type is decided by what others usually cannot see.
#[test]
fn follows_types_that_values_narrow() {
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "skipLibCheck": true, "types": [],
        "lib": ["es2022"], "module": "es2022", "moduleResolution": "bundler" }, "include": ["src"] }"#;
    let of_b = "import { a } from './a';\nexport const b: boolean = a();\n";
    let first = "export const a = () => 1;\n";
    let mut project = Watched::new(
        "narrowed",
        &[("tsconfig.json", tsconfig), ("src/a.ts", first), ("src/b.ts", of_b)],
    );
    for (old, new) in [
        (
            "const x: string | number = 1; const y = x; export const a = () => y;",
            "const x: string | number = ''; const y = x; export const a = () => y;",
        ),
        (
            "let x: string | number = 1; export const a = () => x; export function f(): void {}",
            "let x: string | number = 1; export const a = () => x; export function f(): void { x = ''; }",
        ),
        (
            "function f(x?: string) { function g(): void { } if (!x) { throw 1; } return () => x; } export const a = f();",
            "function f(x?: string) { function g(): void { [x] = []; } if (!x) { throw 1; } return () => x; } export const a = f();",
        ),
    ] {
        let mut found = Vec::new();
        for text in [old, new] {
            project.write("src/a.ts", text);
            found.push(project.follow(text, &["src/a.ts"]));
        }
        assert_ne!(found[0], found[1], "{new}");
    }
}
