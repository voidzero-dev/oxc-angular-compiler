//! The source map leads from the code of a template back to the template, as ngtsc's does: to the
//! file of a `templateUrl`, or to the string in the class's file.
//!
//! The expected positions are those of ngtsc 22.3.4's maps of the same files.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};
use oxc_angular_compiler::{
    CompilationMode, ResolvedResources, TransformOptions, TransformResult, transform_angular_file,
};
use oxc_sourcemap::SourceMap;

const CLASS: &str = "{
  user = { name: 'x' };
  items: string[] = [];
  on = true;
  save(name: string) {}
}
";

const PAGE_TEMPLATE: &str = r#"<h1 [title]="user.name">😀 Hello {{ user.name }}!</h1>
<button (click)="save(user.name); on = !on">Save</button>
@if (on) {
  <p>{{ items.length }}</p>
} @else {
  <b>off</b>
}
@for (item of items; track item) {
  <li (click)="save('é' + item)">{{ item }}</li>
}
"#;

/// A component whose metadata is `metadata`.
fn component(metadata: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\n\
         @Component({{\n  selector: 'app-page',\n{metadata}}})\nexport class Page {CLASS}"
    )
}

fn page() -> String {
    component("  templateUrl: './page.html',\n")
}

fn compile(source: &str, options: &TransformOptions) -> TransformResult {
    let resources = ResolvedResources {
        templates: [("./page.html".to_string(), PAGE_TEMPLATE.to_string())].into(),
        styles: Default::default(),
    };
    let result = transform_angular_file(
        &Allocator::default(),
        "/app/page.component.ts",
        source,
        Some(options),
        Some(&resources),
    );
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result
}

fn with_map() -> TransformOptions {
    TransformOptions { sourcemap: true, ..Default::default() }
}

/// Each instruction, or member of the component, with a mapping of its own in `code`, and the line
/// and column that it leads to, both from 1.
fn mapped_names(code: &str, map: &str) -> Vec<String> {
    let map = SourceMap::from_json_string(map).unwrap();
    let lines: Vec<Vec<u16>> = code.split('\n').map(|line| line.encode_utf16().collect()).collect();
    let mut names = Vec::new();
    for token in map.get_tokens() {
        let Some(source) = token.get_source_id() else { continue };
        let source = map.get_source(source).unwrap().rsplit('/').next().unwrap();
        let text = String::from_utf16_lossy(
            &lines[token.get_dst_line() as usize][token.get_dst_col() as usize..],
        );
        let end = text.find(|c: char| !(c.is_alphanumeric() || "_$.".contains(c)));
        let name = &text[..end.unwrap_or(text.len())];
        if name.starts_with("i0.ɵɵ") || name.starts_with("ctx") {
            let (line, column) = (token.get_src_line() + 1, token.get_src_col() + 1);
            names.push(format!("{name} {source}:{line}:{column}"));
        }
    }
    names
}

/// The mapped names of a component's template and host bindings. Its definition, whose text is all
/// generated, has none of its own.
fn template_names(result: &TransformResult) -> Vec<String> {
    mapped_names(&result.code, result.map.as_ref().unwrap())
}

#[test]
fn template_file() {
    let result = compile(&page(), &with_map());
    assert_eq!(
        template_names(&result),
        [
            "i0.ɵɵdomElementStart page.html:4:3",
            "i0.ɵɵtext page.html:4:6",
            "i0.ɵɵdomElementEnd page.html:4:24",
            "i0.ɵɵadvance page.html:4:6",
            "i0.ɵɵtextInterpolate page.html:4:6",
            "i0.ɵɵdomElementStart page.html:6:3",
            "i0.ɵɵtext page.html:6:6",
            "i0.ɵɵdomElementEnd page.html:6:9",
            "i0.ɵɵdomElementStart page.html:9:3",
            "i0.ɵɵdomListener page.html:9:7",
            "ctx_r0.save page.html:9:16",
            "i0.ɵɵtext page.html:9:34",
            "i0.ɵɵdomElementEnd page.html:9:44",
            "i0.ɵɵadvance page.html:9:34",
            "i0.ɵɵtextInterpolate page.html:9:34",
            "i0.ɵɵdomElementStart page.html:1:1",
            "i0.ɵɵtext page.html:1:25",
            "i0.ɵɵdomElementEnd page.html:1:50",
            "i0.ɵɵdomElementStart page.html:2:1",
            "i0.ɵɵdomListener page.html:2:9",
            "ctx.save page.html:2:18",
            "i0.ɵɵtext page.html:2:45",
            "i0.ɵɵdomElementEnd page.html:2:49",
            "i0.ɵɵconditionalCreate page.html:3:1",
            "i0.ɵɵrepeaterCreate page.html:8:1",
            "i0.ɵɵdomProperty page.html:1:5",
            "i0.ɵɵadvance page.html:1:25",
            "i0.ɵɵtextInterpolate1 page.html:1:25",
            "i0.ɵɵadvance page.html:3:1",
            "i0.ɵɵconditional page.html:3:1",
            "i0.ɵɵadvance page.html:8:1",
            "i0.ɵɵrepeater page.html:8:1",
        ]
    );
    let map = SourceMap::from_json_string(result.map.as_ref().unwrap()).unwrap();
    assert_eq!(
        map.get_sources().flatten().collect::<Vec<_>>(),
        ["/app/page.component.ts", "/app/page.html"]
    );
    assert_eq!(map.get_source_content(1), Some(PAGE_TEMPLATE));
}

/// Lines end with `\r\n`, and columns count UTF-16 code units.
#[test]
fn inline_template_with_crlf() {
    let source = component(
        "  template: `
    <i>é😀</i><button (click)=\"save('😀')\">
      {{ on }}
    </button>
  `,
",
    )
    .replace('\n', "\r\n");
    assert_eq!(
        template_names(&compile(&source, &with_map())),
        [
            "i0.ɵɵdomElementStart page.component.ts:6:5",
            "i0.ɵɵtext page.component.ts:6:8",
            "i0.ɵɵdomElementEnd page.component.ts:6:11",
            "i0.ɵɵdomElementStart page.component.ts:6:15",
            "i0.ɵɵdomListener page.component.ts:6:23",
            "ctx.save page.component.ts:6:32",
            "i0.ɵɵtext page.component.ts:7:7",
            "i0.ɵɵdomElementEnd page.component.ts:8:5",
            "i0.ɵɵadvance page.component.ts:7:7",
            "i0.ɵɵtextInterpolate1 page.component.ts:7:7",
        ]
    );
}

/// The columns are those in the file, where an escape is longer than what it stands for.
#[test]
fn inline_template_with_escapes() {
    let source = component(concat!(
        r#"  template: '<i title="it\'s \u{1F600}">\x41\n</i>"#,
        r#"<button (click)="save(\'\')">{{ on }}</button>',"#,
        "\n",
    ));
    assert_eq!(
        template_names(&compile(&source, &with_map())),
        [
            "i0.ɵɵdomElementStart page.component.ts:5:14",
            "i0.ɵɵtext page.component.ts:5:41",
            "i0.ɵɵdomElementEnd page.component.ts:5:47",
            "i0.ɵɵdomElementStart page.component.ts:5:51",
            "i0.ɵɵdomListener page.component.ts:5:59",
            "ctx.save page.component.ts:5:68",
            "i0.ɵɵtext page.component.ts:5:80",
            "i0.ɵɵdomElementEnd page.component.ts:5:88",
            "i0.ɵɵadvance page.component.ts:5:80",
            "i0.ɵɵtextInterpolate page.component.ts:5:80",
        ]
    );
}

/// ngtsc parses a host binding as if it were written where the class has its name.
#[test]
fn host_bindings() {
    let source = component(
        "  template: '',\n  host: { '[title]': 'user.name', '(click)': 'save(user.name)' },\n",
    );
    assert_eq!(
        template_names(&compile(&source, &with_map())),
        [
            "i0.ɵɵlistener page.component.ts:8:14",
            "ctx.save page.component.ts:8:14",
            "i0.ɵɵdomProperty page.component.ts:8:14",
        ]
    );
}

/// A host binding can be longer than the rest of the file. The file with the template comes next
/// in the map, but is not where it leads to.
#[test]
fn host_bindings_past_the_end_of_the_file() {
    let handler = format!("{}save(items)", "on = !on; ".repeat(30));
    let metadata =
        format!("  templateUrl: './page.html',\n  host: {{ '(click)': '{handler}' }},\n");
    let result = compile(&component(&metadata), &with_map());
    let names = template_names(&result);
    let listener = names.iter().position(|name| name.starts_with("i0.ɵɵlistener")).unwrap();
    assert_eq!(names[listener], "i0.ɵɵlistener page.component.ts:8:14");
    assert_eq!(names[listener + 1], "ctx.save page.component.ts:14:1");
}

/// ngtsc maps the literals in a constant that is declared before the class, in a `@for` and a `@let`
/// counted from the start of the block.
#[test]
fn literals_in_constants() {
    let source = component(
        "  template: `@for (item of [10, 'a', on, /x/g]; track item) {{{ item }}}\n\
         @let list = [20, null];\n{{ list }}`,\n",
    );
    let result = compile(&source, &with_map());
    let map = SourceMap::from_json_string(result.map.as_ref().unwrap()).unwrap();
    let lines: Vec<&str> = result.code.split('\n').collect();
    let literals: Vec<_> = map
        .get_tokens()
        .filter_map(|token| {
            let line = lines[token.get_dst_line() as usize];
            let rest =
                line.starts_with("const _c").then(|| &line[token.get_dst_col() as usize..])?;
            let literal = rest.split([',', ']']).next().filter(|literal| !literal.is_empty())?;
            Some(format!("{literal} {}:{}", token.get_src_line() + 1, token.get_src_col() + 1))
        })
        .collect();
    assert_eq!(literals, ["10 5:15", "\"a\" 5:19", "/x/g 5:14", "20 6:14", "null 6:18"]);
}

/// A declaration has the template as one string, which is mapped as a whole.
#[test]
fn partial_declaration() {
    let partial = TransformOptions { compilation_mode: CompilationMode::Partial, ..with_map() };
    let result = compile(&page(), &partial);
    let map = SourceMap::from_json_string(result.map.as_ref().unwrap()).unwrap();
    let in_template: Vec<_> = map
        .get_tokens()
        .filter(|token| token.get_source_id() == Some(1))
        .map(|token| {
            let line = result.code.split('\n').nth(token.get_dst_line() as usize).unwrap();
            let line: Vec<u16> = line.encode_utf16().collect();
            let column = token.get_dst_col() as usize;
            let before = String::from_utf16_lossy(&line[..column]);
            let from = before.trim_end_matches(' ').rsplit([' ', ',']).next().unwrap().to_string();
            (from, token.get_src_line(), token.get_src_col())
        })
        .collect();
    assert_eq!(in_template[0].1, 0, "the start of the template");
    assert_eq!(in_template[0].2, 0, "the start of the template");
    assert_eq!((in_template[1].1, in_template[1].2), (10, 0), "the end of the template");
    assert_eq!(in_template.len(), 2, "{in_template:?}");
    assert!(in_template[0].0.ends_with("template:"), "{in_template:?}");
}

/// The map changes nothing in the code.
#[test]
fn code_is_the_same_without_a_map() {
    let host = component("  template: '{{ on }}',\n  host: { '(click)': 'save(user.name)' },\n");
    for source in [page(), host] {
        for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
            let mapped = TransformOptions { compilation_mode, ..with_map() };
            let plain = TransformOptions { sourcemap: false, ..mapped.clone() };
            let result = compile(&source, &plain);
            assert!(result.map.is_none());
            assert_eq!(result.code, compile(&source, &mapped).code);
        }
    }
}

/// Angular's linker maps the code to the string of the declaration, also if the library's template
/// was a file.
#[test]
fn linked_declaration() {
    let library = r#"import * as i0 from '@angular/core';

class LibButton {
  on = true;
  save(name) {}
  static ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "22.0.0", version: "22.3.4", type: LibButton, isStandalone: true, selector: "lib-button", ngImport: i0, template: "<i title=\"\u00e9\">\u{1F600}</i>\n<button (click)=\"save('é'); on = !on\">{{ on }}</button>\n@if (on) { <b>on</b> }" });
}
export { LibButton };
"#;
    let link = |sourcemap| {
        let options = LinkOptions { sourcemap, ..Default::default() };
        link_with_options(&Allocator::default(), library, "lib.mjs", &options)
    };
    let result = link(true);
    let names = mapped_names(&result.code, result.map.as_ref().unwrap());
    // Babel gives all the `i0` of a file the position of the first `ngImport`. These are the
    // positions that Angular's linker sets for the instructions.
    assert_eq!(
        names,
        [
            "i0.ɵɵdomElementStart lib.mjs:6:275",
            "i0.ɵɵtext lib.mjs:6:278",
            "i0.ɵɵdomElementEnd lib.mjs:6:280",
            "i0.ɵɵdomElementStart lib.mjs:6:170",
            "i0.ɵɵtext lib.mjs:6:190",
            "i0.ɵɵdomElementEnd lib.mjs:6:199",
            "i0.ɵɵdomElementStart lib.mjs:6:205",
            "i0.ɵɵdomListener lib.mjs:6:213",
            "ctx.save lib.mjs:6:223",
            "i0.ɵɵtext lib.mjs:6:245",
            "i0.ɵɵdomElementEnd lib.mjs:6:253",
            "i0.ɵɵconditionalCreate lib.mjs:6:264",
            "i0.ɵɵadvance lib.mjs:6:245",
            "i0.ɵɵtextInterpolate lib.mjs:6:245",
            "i0.ɵɵadvance lib.mjs:6:264",
            "i0.ɵɵconditional lib.mjs:6:264",
        ]
    );
    assert_eq!(result.code, link(false).code);
}
