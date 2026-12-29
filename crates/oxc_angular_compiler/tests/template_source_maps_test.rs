//! The source map leads from the code of a template back to the template, as ngtsc's does: to the
//! file of a `templateUrl`, or to the string in the class's file.
//!
//! The expected positions are those of ngtsc 22.3.4's maps of the same files.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, ComponentHmrUpdateInput, ResolvedResources, TransformOptions,
    TransformResult, compile_component_hmr_update, transform_angular_file,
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

fn resources() -> ResolvedResources {
    ResolvedResources {
        templates: [("./page.html".to_string(), PAGE_TEMPLATE.to_string())].into(),
        styles: Default::default(),
    }
}

fn compile(source: &str, options: &TransformOptions) -> TransformResult {
    let result = transform_angular_file(
        &Allocator::default(),
        "/app/page.component.ts",
        source,
        Some(options),
        Some(&resources()),
    );
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result
}

fn with_map() -> TransformOptions {
    TransformOptions { sourcemap: true, ..Default::default() }
}

/// Each word of `code` with a mapping of its own, and the line and column that it leads to, both
/// from 1.
fn mapped_words(code: &str, map: &str) -> Vec<String> {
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
        if !name.is_empty() {
            let (line, column) = (token.get_src_line() + 1, token.get_src_col() + 1);
            names.push(format!("{name} {source}:{line}:{column}"));
        }
    }
    names
}

/// The [`mapped_words`] that are an instruction or a member of the component.
fn mapped_names(code: &str, map: &str) -> Vec<String> {
    let mut names = mapped_words(code, map);
    names.retain(|name| name.starts_with("i0.ɵɵ") || name.starts_with("ctx"));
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

/// In a structural directive ngtsc counts from the start of its value in the text after the entities
/// are read: `else` is 5 columns behind its place after `&nbsp;`, and 3 after `&lt;`.
#[test]
fn structural_directive_with_entities() {
    let source = component(
        "  template: `<b *ngIf=\"&nbsp;on; else user\"></b><b *ngIf=\"on &lt; 1; else user\"></b>`,\n",
    );
    let result = compile(&source, &with_map());
    let map = SourceMap::from_json_string(result.map.as_ref().unwrap()).unwrap();
    let lines: Vec<Vec<u16>> =
        result.code.split('\n').map(|line| line.encode_utf16().collect()).collect();
    let bindings: Vec<_> = map
        .get_tokens()
        .filter_map(|token| {
            let rest = &lines[token.get_dst_line() as usize][token.get_dst_col() as usize..];
            let rest = String::from_utf16_lossy(rest);
            let name = ["i0.ɵɵdomProperty(\"ngIf\"", "(\"ngIfElse\""]
                .into_iter()
                .find(|name| rest.starts_with(name))?;
            Some((name, token.get_src_line() + 1, token.get_src_col() + 1))
        })
        .collect();
    let (first, second) = ("i0.ɵɵdomProperty(\"ngIf\"", "(\"ngIfElse\"");
    assert_eq!(bindings, [(first, 5, 18), (second, 5, 29), (first, 5, 53), (second, 5, 67)]);
}

/// So does a listener, in UTF-16 units: `&nbsp;` is one, which is two bytes in UTF-8.
#[test]
fn listeners_with_entities() {
    let source = component(concat!(
        "  template: `<b (click)=\"save('&nbsp;'); save('é')\"></b>",
        "<b (click)=\"on = 1 &lt; 2; save('x')\"></b>",
        "<b title=\"&copy; {{ '&nbsp;' }}\" (click)=\"&nbsp;save('')\"></b>`,\n",
    ));
    let mut names = template_names(&compile(&source, &with_map()));
    names.retain(|name| name.contains("Listener") || name.starts_with("ctx"));
    assert_eq!(
        names,
        [
            "i0.ɵɵdomListener page.component.ts:5:17",
            "ctx.save page.component.ts:5:26",
            "ctx.save page.component.ts:5:37",
            "i0.ɵɵdomListener page.component.ts:5:60",
            "ctx.save page.component.ts:5:81",
            "i0.ɵɵdomListener page.component.ts:5:132",
            "ctx.save page.component.ts:5:142",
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

/// With comments between the properties, shorthand ones, a namespace with two bodies and
/// constructor parameters, which ngtsc writes below `/* @ts-ignore */`.
const COPIED_METADATA: &str = "import { Component, Inject, Injectable } from '@angular/core';

const selector = 'app-page';
const providers: any[] = [];

namespace tokens { export const NAME = 'name'; }
namespace tokens { @Injectable() export class Store { constructor(@Inject(NAME) name: string) {} } }

@Component({
  // The name of the element
  selector,
  providers, // for the whole page
  /* one line */ template: '<b>{{ on }}</b>',
})
export class Page {
  on = true;
  constructor(readonly store: tokens.Store, @Inject(selector) readonly name: string) {}
}
";

/// The properties that ngtsc copies into the class metadata keep their comments, and each is mapped
/// to where it is.
#[test]
fn copied_metadata() {
    let result = compile(COPIED_METADATA, &with_map());
    let start = result.code.rfind("i0.ɵsetClassMetadata(Page").unwrap();
    for text in ["// The name of the element\n", "/* one line */ template:", "providers,"] {
        assert!(result.code[start..].contains(text), "{text}: {}", &result.code[start..]);
    }
    let words = mapped_words(&result.code, result.map.as_ref().unwrap());
    let start = words.iter().rposition(|word| word.starts_with("Component ")).unwrap();
    assert_eq!(
        words[start - 1..][..5],
        [
            "Page page.component.ts:15:14",
            "Component page.component.ts:9:2",
            "selector page.component.ts:11:3",
            "providers page.component.ts:12:3",
            "template page.component.ts:13:18",
        ]
    );
    // `tokens.NAME`: only `NAME` is written in the class, and all of it leads there.
    assert!(
        words.contains(&"tokens.NAME page.component.ts:7:75".to_string()),
        "{words:?}: {}",
        result.code
    );
}

/// Angular 22 declares the messages after the first 250 in functions of their own.
#[test]
fn messages_in_functions() {
    let messages: String = (0..252).map(|i| format!("<i i18n>{i} {{{{ on }}}}</i>\n")).collect();
    let source = component(&format!("  template: `\n{messages}`,\n"));
    let result = compile(&source, &with_map());
    let start = result.code.find("function i18n_251() {").unwrap();
    let code = &result.code[start..];
    assert!(code[..code.find("\n}").unwrap()].contains("$localize"), "{code}");
    let words = mapped_words(&result.code, result.map.as_ref().unwrap());
    let messages: Vec<_> = words.iter().filter(|word| word.starts_with("$localize ")).collect();
    assert_eq!(messages.len(), 252);
    // The functions come before the definition.
    assert_eq!(messages[0], "$localize page.component.ts:256:9");
    assert_eq!(messages[1], "$localize page.component.ts:257:9");
    assert_eq!(messages[2], "$localize page.component.ts:6:9");
}

/// The code that loads updates mentions the class. The module of an update has no map.
#[test]
fn hot_updates() {
    let hmr = TransformOptions { hmr: true, ..with_map() };
    let result = compile(&page(), &hmr);
    let words = mapped_words(&result.code, result.map.as_ref().unwrap());
    let page = "Page page.component.ts:7:14".to_string();
    // In `ɵɵreplaceMetadata(Page, …)`
    assert_eq!(words.last(), Some(&page), "{}", result.code);
    let plain = TransformOptions { sourcemap: false, ..hmr.clone() };
    assert_eq!(compile(&self::page(), &plain).code, result.code);

    let update = |options: &TransformOptions| {
        let source = self::page();
        let input = ComponentHmrUpdateInput {
            class_name: "Page",
            source_fingerprint: None,
            compiled_class_names: None,
        };
        let resources = resources();
        let allocator = Allocator::default();
        let path = "/app/page.component.ts";
        let options = Some(options);
        compile_component_hmr_update(&allocator, path, &source, &input, options, Some(&resources))
    };
    let module = update(&plain).module.unwrap();
    assert!(module.contains("ɵɵdefineComponent"), "{module}");
    assert_eq!(update(&hmr).module.unwrap(), module);
}

/// The map changes nothing in the code.
#[test]
fn code_is_the_same_without_a_map() {
    let host = component("  template: '{{ on }}',\n  host: { '(click)': 'save(user.name)' },\n");
    let i18n =
        "  template: '<b i18n title=\"t\" i18n-title>{{ on }} <i>{a, select, x {y}}</i></b>',\n";
    for source in [page(), host, component(i18n), COPIED_METADATA.to_string()] {
        for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
            for angular_version in [None, AngularVersion::parse("19.2.0")] {
                let mapped = TransformOptions { compilation_mode, angular_version, ..with_map() };
                let plain = TransformOptions { sourcemap: false, ..mapped.clone() };
                let result = compile(&source, &plain);
                assert!(result.map.is_none());
                assert_eq!(result.code, compile(&source, &mapped).code);
            }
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

/// Angular's linker also links the declarations in the metadata of another one. The code after one
/// leads to the outer declaration again.
#[test]
fn linked_declarations_in_a_declaration() {
    let library = r#"import * as i0 from '@angular/core';
class B {}
class C {
  static ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.3.4", ngImport: i0, type: C, isStandalone: true, selector: "c", template: "<i></i>", providers: [
    { provide: B, useFactory: i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "22.3.4", ngImport: i0, type: B, deps: [], target: i0.ɵɵFactoryTarget.Injectable }) }, B] });
}
i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "22.3.4", ngImport: i0, type: C, deps: [], target: i0.ɵɵFactoryTarget.Injectable }).last;
"#;
    let link = |sourcemap| {
        let options = LinkOptions { sourcemap, ..Default::default() };
        link_with_options(&Allocator::default(), library, "lib.mjs", &options)
    };
    let result = link(true);
    let map = SourceMap::from_json_string(result.map.as_ref().unwrap()).unwrap();
    let source_of = |text: &str| {
        let start = result.code.find(text).unwrap_or_else(|| panic!("{text}: {}", result.code));
        let line = result.code[..start].matches('\n').count();
        let line_start = result.code[..start].rfind('\n').map_or(0, |newline| newline + 1);
        let column = result.code[line_start..start].encode_utf16().count();
        let token = map
            .get_tokens()
            .filter(|token| token.get_dst_line() as usize == line)
            .take_while(|token| token.get_dst_col() as usize <= column)
            .last()
            .unwrap();
        format!("{}:{}", token.get_src_line() + 1, token.get_src_col() + 1)
    };
    let (outer, nested, last) = ("4:17", "5:31", "7:1");
    for (text, expected) in [
        ("function B_Factory(", nested),
        ("return new (__ngFactoryType__ || B)", nested),
        (" }, B]", outer),
        ("i0.ɵɵdomElement(0", "4:153"),
        (";(function C_Factory(", last),
        ("return new (__ngFactoryType__ || C)", last),
        (".last;", "7:139"),
    ] {
        assert_eq!(source_of(text), expected, "{text}: {}", result.code);
    }
    assert_eq!(result.code, link(false).code);
}
