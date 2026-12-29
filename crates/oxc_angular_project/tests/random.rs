//! Projects of random files.
//!
//! They have what decides a scope in many combinations: NgModules and standalone classes, lists in
//! constants, barrels with `export *` (some in a circle), renamed and default exports, namespaces,
//! base classes, host directives, packages with declaration files, and a few mistakes. `updates`
//! edits them and compares the updated project with a new one. The example `random` writes them to
//! the disk, for the oracle.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::iter::repeat_with;
use std::path::Path;

/// Whether a file has an extension.
fn is_a(name: &str, extension: &str) -> bool {
    Path::new(name).extension().is_some_and(|other| other == extension)
}

/// `splitmix64`
pub struct Random(u64);

impl Random {
    /// The same numbers for the same seed.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut number = self.0;
        number = (number ^ (number >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        number = (number ^ (number >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        number ^ (number >> 31)
    }

    /// A number below `end`.
    pub fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.next() % end as u64).expect("it is below a usize")
    }

    /// True in some of 100 cases.
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'t, T: ?Sized>(&mut self, items: &[&'t T]) -> &'t T {
        items[self.below(items.len())]
    }
}

/// What a class is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    NgModule,
    Component,
    Standalone,
    Directive,
    StandaloneDirective,
    Pipe,
    StandalonePipe,
    Plain,
}

impl Kind {
    const ALL: [Self; 8] = [
        Self::NgModule,
        Self::Component,
        Self::Standalone,
        Self::Directive,
        Self::StandaloneDirective,
        Self::Pipe,
        Self::StandalonePipe,
        Self::Plain,
    ];

    /// The end of the name of the class of this kind: each file has one of most.
    fn suffix(self) -> &'static str {
        match self {
            Self::NgModule => "Module",
            Self::Component => "Cmp",
            Self::Standalone => "AloneCmp",
            Self::Directive => "Dir",
            Self::StandaloneDirective => "AloneDir",
            Self::Pipe => "Pipe",
            Self::StandalonePipe => "AlonePipe",
            Self::Plain => "Base",
        }
    }
}

/// How many files of each sort there are. They are named by a number, and not all have to be there.
#[derive(Clone, Copy)]
struct Size {
    sources: usize,
    barrels: usize,
    packages: usize,
}

/// A project of random files.
pub struct RandomProject {
    random: Random,
    size: Size,
    /// Whether a class can be its own base class or host directive.
    has_circles: bool,
    /// By name, relative to the directory of the project.
    texts: BTreeMap<String, String>,
}

/// The packages that all projects have, in the fixtures.
const CORE: [&str; 3] = [
    "node_modules/@angular/core/package.json",
    "node_modules/@angular/core/types/core.d.ts",
    "node_modules/@angular/core/types/_signals-chunk.d.ts",
];

impl RandomProject {
    /// A project of about `sources` files. ngtsc does not end if a class is its own base class or
    /// host directive: with `has_circles` that happens.
    pub fn new(seed: u64, sources: usize, has_circles: bool) -> Self {
        let size = Size { sources, barrels: 2 + sources / 6, packages: 2 + sources / 8 };
        let mut project =
            Self { random: Random::new(seed), size, has_circles, texts: BTreeMap::new() };
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packages");
        for name in CORE {
            let file =
                packages.join(name.strip_prefix("node_modules/").expect("it is in a package"));
            let text = fs::read_to_string(&file);
            let text = text.unwrap_or_else(|error| panic!("{}: {error}", file.display()));
            project.texts.insert(name.to_owned(), text);
        }
        for name in project.names() {
            // The oracle needs all templates.
            if project.random.chance(92) || is_a(&name, "html") {
                project.write(&name);
            }
        }
        project
    }

    /// The files that can be there.
    fn names(&self) -> Vec<String> {
        let sources = (0..self.size.sources)
            .flat_map(|number| [format!("src/s{number}.ts"), format!("src/s{number}.html")]);
        let barrels = (0..self.size.barrels).map(|number| format!("src/b{number}.ts"));
        let packages = (0..self.size.packages).flat_map(|number| {
            [
                format!("node_modules/p{number}/package.json"),
                format!("node_modules/p{number}/index.d.ts"),
                format!("node_modules/p{number}/chunk.d.ts"),
            ]
        });
        sources.chain(barrels).chain(packages).collect()
    }

    /// The texts of the files by their name.
    pub fn texts(&self) -> &BTreeMap<String, String> {
        &self.texts
    }

    /// The names of the source files.
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        let names = self.texts.keys().map(String::as_str);
        names.filter(|name| name.starts_with("src/") && is_a(name, "ts"))
    }

    /// Changes a few files, and returns their names.
    pub fn edit(&mut self) -> Vec<String> {
        let names = self.names();
        let mut changed = BTreeSet::new();
        for _ in 0..=self.random.below(3) {
            let name = names[self.random.below(names.len())].clone();
            match self.random.below(10) {
                // It is there or not, now.
                0 => {
                    if self.texts.remove(&name).is_none() {
                        self.write(&name);
                    }
                }
                // Only the positions are other ones.
                1 if !is_a(&name, "json") => {
                    if let Some(text) = self.texts.get_mut(&name) {
                        let comment = if is_a(&name, "html") { "<!-- -->\n" } else { "// \n" };
                        text.insert_str(0, comment);
                    }
                }
                // It was saved without a change.
                2 => {}
                _ => self.write(&name),
            }
            changed.insert(name);
        }
        changed.into_iter().collect()
    }

    fn write(&mut self, name: &str) {
        let number: usize = {
            let digits = name.trim_start_matches(|letter: char| !letter.is_ascii_digit());
            let end = digits.find(|letter: char| !letter.is_ascii_digit());
            digits[..end.unwrap_or(digits.len())].parse().expect("the name has a number")
        };
        let text = if is_a(name, "html") {
            self.template()
        } else if name.ends_with("package.json") {
            format!(r#"{{"name": "p{number}", "version": "1.0.0", "types": "./index.d.ts"}}"#)
        } else if name.starts_with("src/b") {
            self.barrel()
        } else if name.ends_with("index.d.ts") {
            self.package_index(number)
        } else if name.ends_with("chunk.d.ts") {
            Typings::new(self, number).write()
        } else {
            Source::new(self, number).write()
        };
        self.texts.insert(name.to_owned(), text);
    }

    fn template(&mut self) -> String {
        let mut text = String::from("<div></div>");
        for _ in 0..self.random.below(3) {
            let content = [
                "<ng-content></ng-content>",
                "<ng-content select=\"[slot]\"></ng-content>",
                "<ng-content select=\"header, footer\"/>",
            ];
            text += self.random.pick(&content);
        }
        text
    }

    fn barrel(&mut self) -> String {
        let mut text = String::new();
        for number in 0..self.size.sources {
            let kind = Kind::ALL[self.random.below(Kind::ALL.len())].suffix();
            let other = Kind::ALL[self.random.below(Kind::ALL.len())].suffix();
            let line = match self.random.below(12) {
                0..7 => format!("export * from './s{number}';"),
                7 => format!(
                    "export {{S{number}{kind}, S{number}{kind} as Other{number}}} from './s{number}';"
                ),
                8 => format!("export {{S{number}{kind} as S{number}{other}}} from './s{number}';"),
                9 => format!(
                    "import {{S{number}{kind}}} from './s{number}';\nexport {{S{number}{kind}}};"
                ),
                10 => format!("export * as ns{number} from './s{number}';"),
                _ => String::new(),
            };
            let _ = writeln!(text, "{line}");
        }
        for number in 0..self.size.barrels {
            if self.random.chance(25) {
                let _ = writeln!(text, "export * from './b{number}';");
            }
        }
        if self.random.chance(20) {
            let _ = writeln!(text, "export * from 'p{}';", self.random.below(self.size.packages));
        }
        text + "export {};\n"
    }

    /// The entry of a package. Some classes are not exported, or by another name.
    fn package_index(&mut self, number: usize) -> String {
        if self.random.chance(50) {
            return "export * from './chunk';\n".into();
        }
        let mut text = String::new();
        for kind in Kind::ALL {
            let name = format!("P{number}{}", kind.suffix());
            let line = match self.random.below(10) {
                0 => continue,
                1 => format!("export {{{name} as ɵ{name}}} from './chunk';"),
                _ => format!("export {{{name}}} from './chunk';"),
            };
            let _ = writeln!(text, "{line}");
        }
        text
    }
}

/// The imports of a file that is written.
#[derive(Default)]
struct Imports {
    /// By specifier. A name that starts with `*` or `=` is that of a namespace or default import.
    names: BTreeMap<String, BTreeSet<String>>,
}

impl Imports {
    fn add(&mut self, specifier: &str, name: String) {
        self.names.entry(specifier.to_owned()).or_default().insert(name);
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for (specifier, names) in &self.names {
            let mut named = Vec::new();
            for name in names {
                if let Some(namespace) = name.strip_prefix('*') {
                    let _ = writeln!(text, "import * as {namespace} from '{specifier}';");
                } else if let Some(name) = name.strip_prefix('=') {
                    let _ = writeln!(text, "import {name} from '{specifier}';");
                } else {
                    named.push(name.as_str());
                }
            }
            if !named.is_empty() {
                let _ = writeln!(text, "import {{{}}} from '{specifier}';", named.join(", "));
            }
        }
        text
    }
}

/// A source file that is written.
struct Source<'p> {
    project: &'p mut RandomProject,
    number: usize,
    imports: Imports,
    /// The classes that are declared so far.
    declared: Vec<Kind>,
    /// Names that an import has already, with its specifier.
    bound: BTreeMap<String, String>,
}

impl<'p> Source<'p> {
    fn new(project: &'p mut RandomProject, number: usize) -> Self {
        Self {
            project,
            number,
            imports: Imports::default(),
            declared: Vec::new(),
            bound: BTreeMap::new(),
        }
    }

    fn write(mut self) -> String {
        let mut order: Vec<Kind> = Vec::new();
        for kind in Kind::ALL {
            if self.project.random.chance(75) {
                let place = self.project.random.below(order.len() + 1);
                order.insert(place, kind);
            }
        }
        let default = self.project.random.below(order.len() + 3);
        let mut body = String::new();
        for (place, &kind) in order.iter().enumerate() {
            body += &self.class(kind, &order, place == default);
            self.declared.push(kind);
            if self.project.random.chance(15) {
                let name = format!("S{}List", self.number);
                if !body.contains(&format!("const {name} ")) {
                    let list = self.list(&[kind], 2);
                    let _ = writeln!(body, "export const {name} = [{list}] as const;");
                }
            }
        }
        for (name, _) in [("Component", 0), ("Directive", 0), ("Pipe", 0), ("NgModule", 0)] {
            if body.contains(&format!("@{name}(")) {
                self.imports.add("@angular/core", name.into());
            }
        }
        for name in ["forwardRef", "ModuleWithProviders", "CUSTOM_ELEMENTS_SCHEMA"] {
            if body.contains(name) {
                self.imports.add("@angular/core", name.into());
            }
        }
        self.imports.text() + &body + "export {};\n"
    }

    /// An expression for a class of some kind that is not made from this one, unless there can be
    /// circles.
    fn refer_before(&mut self, kinds: &[Kind]) -> String {
        if self.project.has_circles {
            return self.refer(kinds);
        }
        let kind = kinds[self.project.random.below(kinds.len())];
        if self.number == 0 || self.project.random.chance(30) {
            let number = self.project.random.below(self.project.size.packages);
            return self.import(&format!("p{number}"), &format!("P{number}{}", kind.suffix()));
        }
        let number = self.project.random.below(self.number);
        self.import(&format!("./s{number}"), &format!("S{number}{}", kind.suffix()))
    }

    /// An expression for a class of some kind, from any file.
    fn refer(&mut self, kinds: &[Kind]) -> String {
        let random = &mut self.project.random;
        let kind = kinds[random.below(kinds.len())];
        let suffix = kind.suffix();
        if random.chance(20) {
            let number = random.below(self.project.size.packages);
            let name = format!("P{number}{suffix}");
            let specifier = format!("p{number}");
            return self.import(&specifier, &name);
        }
        let number = random.below(self.project.size.sources);
        let name = format!("S{number}{suffix}");
        if number == self.number {
            return if self.declared.contains(&kind) {
                name
            } else {
                format!("forwardRef(() => {name})")
            };
        }
        let specifier = if random.chance(30) {
            format!("./b{}", random.below(self.project.size.barrels))
        } else {
            format!("./s{number}")
        };
        self.import(&specifier, &name)
    }

    fn import(&mut self, specifier: &str, name: &str) -> String {
        let random = &mut self.project.random;
        let tail = specifier.trim_start_matches("./");
        match random.below(12) {
            0 | 1 => {
                self.imports.add(specifier, format!("*{tail}"));
                format!("{tail}.{name}")
            }
            2 => {
                self.imports.add(specifier, format!("=default_{tail}"));
                format!("default_{tail}")
            }
            3 => {
                self.imports.add(specifier, format!("{name} as {tail}_{name}"));
                format!("{tail}_{name}")
            }
            _ => {
                let bound = self.bound.entry(name.to_owned()).or_insert_with(|| specifier.into());
                let specifier = bound.clone();
                self.imports.add(&specifier, name.into());
                name.into()
            }
        }
    }

    /// The elements of a list with classes of some kinds.
    fn list(&mut self, kinds: &[Kind], most: usize) -> String {
        let count = self.project.random.below(most + 1);
        let mut elements = Vec::new();
        for _ in 0..count {
            let random = &mut self.project.random;
            let element = match random.below(60) {
                0 => "undefined".into(),
                1 => self.refer(&[Kind::Plain]),
                2 => "NotThere".into(),
                3..7 => {
                    // Nor does ngtsc end if a constant is computed with itself.
                    let end = self.project.size.sources;
                    let end = if self.project.has_circles { end } else { self.number };
                    if end == 0 {
                        continue;
                    }
                    let number = random.below(end);
                    if number == self.number {
                        continue;
                    }
                    let spread = if random.chance(60) { "..." } else { "" };
                    let list = self.import(&format!("./s{number}"), &format!("S{number}List"));
                    format!("{spread}{list}")
                }
                7..9 => format!("[{}]", self.refer(kinds)),
                9..11 => format!("forwardRef(() => {})", self.refer(kinds)),
                11..14 if kinds.contains(&Kind::NgModule) => {
                    format!("{}.forRoot()", self.refer(&[Kind::NgModule]))
                }
                _ => self.refer(kinds),
            };
            elements.push(element);
        }
        elements.join(", ")
    }

    fn class(&mut self, kind: Kind, order: &[Kind], is_default: bool) -> String {
        let name = format!("S{}{}", self.number, kind.suffix());
        let mut fields = Vec::new();
        let mut body = String::new();
        let mut decorator = "";
        match kind {
            Kind::NgModule => {
                decorator = "NgModule";
                self.ng_module(order, &mut fields);
                if self.project.random.chance(40) {
                    let _ = writeln!(
                        body,
                        "  static forRoot(): ModuleWithProviders<{name}> {{ return {{ngModule: {name}}}; }}"
                    );
                }
            }
            Kind::Component | Kind::Standalone | Kind::Directive | Kind::StandaloneDirective => {
                let is_component = matches!(kind, Kind::Component | Kind::Standalone);
                decorator = if is_component { "Component" } else { "Directive" };
                self.directive(kind, is_component, &mut fields, &mut body);
            }
            Kind::Pipe | Kind::StandalonePipe => {
                decorator = "Pipe";
                fields.push(format!("name: '{}'", name.to_lowercase()));
                if kind == Kind::Pipe {
                    fields.push("standalone: false".into());
                }
                body += "  transform(value: string) { return value; }\n";
            }
            Kind::Plain => {}
        }
        let mut text = String::new();
        if !decorator.is_empty() {
            let _ = writeln!(text, "@{decorator}({{{}}})", fields.join(", "));
        }
        let extends = if kind != Kind::NgModule && self.project.random.chance(25) {
            let base =
                self.refer_before(&[Kind::Plain, Kind::Directive, Kind::StandaloneDirective, kind]);
            // A base class that is declared later is an error of TypeScript.
            if base.starts_with("forwardRef") || base == name {
                String::new()
            } else {
                format!(" extends {base}")
            }
        } else {
            String::new()
        };
        let export = match (is_default, self.project.random.below(20)) {
            (true, _) => "export default ",
            (false, 0) => "",
            _ => "export ",
        };
        let _ = writeln!(text, "{export}class {name}{extends} {{\n{body}}}");
        if is_default {
            let _ = writeln!(text, "export {{{name}}};");
        }
        text
    }

    fn ng_module(&mut self, order: &[Kind], fields: &mut Vec<String>) {
        let mut own = Vec::new();
        for kind in [Kind::Component, Kind::Directive, Kind::Pipe] {
            if order.contains(&kind) && self.project.random.chance(85) {
                let name = format!("S{}{}", self.number, kind.suffix());
                own.push(if self.declared.contains(&kind) {
                    name
                } else {
                    format!("forwardRef(() => {name})")
                });
            }
        }
        let mut exports = Vec::new();
        for name in &own {
            if self.project.random.chance(50) {
                exports.push(name.clone());
            }
        }
        if self.project.random.chance(8) {
            own.push(self.refer(&[Kind::Component, Kind::Directive, Kind::StandalonePipe]));
        }
        let kinds = [
            Kind::NgModule,
            Kind::NgModule,
            Kind::Standalone,
            Kind::StandaloneDirective,
            Kind::StandalonePipe,
        ];
        let imports = self.list(&kinds, 3);
        if self.project.random.chance(50) {
            exports.push(self.list(&kinds, 2));
        }
        if self.project.random.chance(4) {
            exports.push(self.refer(&[Kind::Component, Kind::Pipe]));
        }
        exports.retain(|list| !list.is_empty());
        for (name, list) in [
            ("declarations", own.join(", ")),
            ("imports", imports),
            ("exports", exports.join(", ")),
        ] {
            if !list.is_empty() {
                fields.push(format!("{name}: [{list}]"));
            }
        }
        if self.project.random.chance(10) {
            fields.push("schemas: [CUSTOM_ELEMENTS_SCHEMA]".into());
        }
    }

    fn directive(
        &mut self,
        kind: Kind,
        is_component: bool,
        fields: &mut Vec<String>,
        body: &mut String,
    ) {
        let name = format!("s{}-{}", self.number, kind.suffix().to_lowercase());
        if self.project.random.chance(90) {
            let selector = if is_component { name } else { format!("[{name}]") };
            fields.push(format!("selector: '{selector}'"));
        }
        if self.project.random.chance(20) {
            fields.push(format!("exportAs: 'e{}, both'", self.number));
        }
        if matches!(kind, Kind::Component | Kind::Directive) {
            fields.push("standalone: false".into());
        }
        if self.project.random.chance(25) {
            let mut list = Vec::new();
            for _ in 0..=self.project.random.below(2) {
                let directive = self.refer_before(&[Kind::StandaloneDirective]);
                list.push(match self.project.random.below(3) {
                    0 => format!("{{directive: {directive}, inputs: ['value: renamed']}}"),
                    1 => format!("{{directive: {directive}, outputs: ['changed']}}"),
                    _ => directive,
                });
            }
            fields.push(format!("hostDirectives: [{}]", list.join(", ")));
        }
        if self.project.random.chance(50) {
            fields.push("inputs: ['value']".into());
            *body += "  value = '';\n";
        }
        if self.project.random.chance(30) {
            fields.push("outputs: ['changed: changedAlias']".into());
            *body += "  changed: unknown;\n";
        }
        if !is_component {
            return;
        }
        if kind == Kind::Standalone {
            let kinds = [
                Kind::NgModule,
                Kind::Standalone,
                Kind::StandaloneDirective,
                Kind::StandalonePipe,
                Kind::NgModule,
            ];
            let imports = self.list(&kinds, 4);
            if !imports.is_empty() {
                fields.push(format!("imports: [{imports}]"));
            }
        }
        if self.project.random.chance(30) {
            fields.push(format!("templateUrl: './s{}.html'", self.number));
        } else {
            let template = self.project.template();
            fields.push(format!("template: `{template}`"));
        }
    }
}

/// A declaration file with the classes of a package.
struct Typings<'p> {
    project: &'p mut RandomProject,
    number: usize,
    imports: Imports,
}

impl<'p> Typings<'p> {
    fn new(project: &'p mut RandomProject, number: usize) -> Self {
        let mut imports = Imports::default();
        imports.add("@angular/core", "*i0".into());
        Self { project, number, imports }
    }

    fn write(mut self) -> String {
        let mut body = String::new();
        for kind in Kind::ALL {
            if self.project.random.chance(80) {
                body += &self.class(kind);
            }
        }
        self.imports.text() + &body + "export {};\n"
    }

    /// Like that of a source file. Without another class it is one that is not there.
    fn refer_before(&mut self, kinds: &[Kind]) -> String {
        if self.project.has_circles {
            return self.refer(kinds);
        }
        if self.number == 0 {
            return "NotThere".into();
        }
        let kind = kinds[self.project.random.below(kinds.len())];
        let number = self.project.random.below(self.number);
        self.import(number);
        format!("p{number}.P{number}{}", kind.suffix())
    }

    fn refer(&mut self, kinds: &[Kind]) -> String {
        let kind = kinds[self.project.random.below(kinds.len())];
        let number = self.project.random.below(self.project.size.packages);
        let name = format!("P{number}{}", kind.suffix());
        if number == self.number {
            return name;
        }
        self.import(number);
        format!("p{number}.{name}")
    }

    /// Imports another package by its name, or as the entry points of one package can.
    fn import(&mut self, number: usize) {
        let is_relative = (self.number + number) % 2 == 1;
        let specifier =
            if is_relative { format!("../p{number}/index") } else { format!("p{number}") };
        self.imports.add(&specifier, format!("*p{number}"));
    }

    fn list(&mut self, kinds: &[Kind], most: usize) -> String {
        let count = self.project.random.below(most + 1);
        if count == 0 {
            return "never".into();
        }
        let names: Vec<_> =
            repeat_with(|| format!("typeof {}", self.refer_before(kinds))).take(count).collect();
        format!("[{}]", names.join(", "))
    }

    fn class(&mut self, kind: Kind) -> String {
        let name = format!("P{}{}", self.number, kind.suffix());
        let selector = name.to_lowercase();
        let is_standalone =
            matches!(kind, Kind::Standalone | Kind::StandaloneDirective | Kind::StandalonePipe);
        let (mut constant, mut extends) = (String::new(), String::new());
        let mut body = String::new();
        match kind {
            Kind::NgModule => {
                let own: Vec<_> = [Kind::Component, Kind::Directive, Kind::Pipe]
                    .iter()
                    .map(|kind| format!("typeof P{}{}", self.number, kind.suffix()))
                    .collect();
                let own = own.join(", ");
                let imports = self.list(&[Kind::NgModule], 2);
                let exports = match self.project.random.below(3) {
                    0 => self.list(&[Kind::NgModule, Kind::StandaloneDirective], 2),
                    1 => format!("[{own}, typeof {}]", self.refer_before(&[Kind::NgModule])),
                    _ => format!("[{own}]"),
                };
                let _ = writeln!(
                    body,
                    "  static forRoot(): i0.ModuleWithProviders<{name}>;\n  static ɵmod: i0.ɵɵNgModuleDeclaration<{name}, [{own}], {imports}, {exports}>;"
                );
            }
            Kind::Pipe | Kind::StandalonePipe => {
                let _ = writeln!(
                    body,
                    "  transform(value: string): string;\n  static ɵpipe: i0.ɵɵPipeDeclaration<{name}, \"{selector}\", {is_standalone}>;"
                );
            }
            Kind::Plain => {}
            _ => {
                let is_component = matches!(kind, Kind::Component | Kind::Standalone);
                if self.project.random.chance(30) {
                    let base = self.refer_before(&[Kind::Plain, Kind::Directive]);
                    if base != name {
                        extends = format!(" extends {base}");
                    }
                    // How a mixin is declared.
                    let ty = match self.project.random.below(6) {
                        0 => format!("typeof {base}"),
                        1 => format!("(new () => {{ mixed: string }}) & typeof {base}"),
                        _ => String::new(),
                    };
                    if !ty.is_empty() {
                        constant = format!("declare const _{name}Base: {ty};\n");
                        extends = format!(" extends _{name}Base");
                    }
                }
                let host_directives = if self.project.random.chance(30) {
                    let directive = self.refer_before(&[Kind::StandaloneDirective]);
                    format!(
                        "[{{ directive: typeof {directive}; inputs: {{ \"value\": \"renamed\"; }}; outputs: {{}}; }}]"
                    )
                } else {
                    "never".into()
                };
                let (field, ty, contents) = if is_component {
                    ("ɵcmp", "ɵɵComponentDeclaration", "[\"*\", \"[slot]\"]")
                } else {
                    ("ɵdir", "ɵɵDirectiveDeclaration", "never")
                };
                let selector = if is_component { selector } else { format!("[{selector}]") };
                let _ = writeln!(
                    body,
                    "  value: string;\n  static {field}: i0.{ty}<{name}, \"{selector}\", [\"both\"], {{ \"value\": {{ \"alias\": \"value\"; \"required\": false; }}; }}, {{ \"changed\": \"changed\"; }}, never, {contents}, {is_standalone}, {host_directives}>;"
                );
            }
        }
        format!("{constant}export declare class {name}{extends} {{\n{body}}}\n")
    }
}
