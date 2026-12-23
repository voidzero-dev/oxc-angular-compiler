//! The whole text of the errors of an expression: `Parser Error: ... in file@line:column`, where
//! the position is the one of the text that holds the expression. The expected strings are
//! `@angular/compiler-cli`'s and its linker's (22.3.0-next.4).

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::link;
use oxc_angular_compiler::{
    AngularVersion, ResolvedResources, TransformOptions, transform_angular_file,
};

fn errors_with(source: &str, version: &str, template: Option<&str>) -> Vec<String> {
    let allocator = Allocator::default();
    let options =
        TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() };
    let resources = template.map(|template| ResolvedResources {
        templates: HashMap::from([("./x.html".to_string(), template.to_string())]),
        styles: HashMap::new(),
    });
    let result =
        transform_angular_file(&allocator, "/w/x.ts", source, Some(&options), resources.as_ref());
    result.diagnostics.iter().map(|d| d.message.to_string()).collect()
}

/// The errors of a component whose `template` is the expression `literal`, on line 3.
fn template_errors(literal: &str) -> Vec<String> {
    let source = format!(
        "import {{Component}} from '@angular/core';\n\
         @Component({{selector: 'x',\n  template: {literal}}})\nexport class X {{}}\n"
    );
    errors_with(&source, "22.3.0", None)
}

/// The errors of a directive whose `host` is the expression `host`, on line 3.
fn host_errors(host: &str, version: &str) -> Vec<String> {
    let source = format!(
        "import {{Directive}} from '@angular/core';\n\
         @Directive({{selector: '[x]',\n  host: {host}}})\nexport class X {{}}\n"
    );
    errors_with(&source, version, None)
}

#[test]
fn the_position_of_a_template_counts_from_0() {
    // The text of an interpolation, the value of an attribute, the parameter of a block.
    assert_eq!(
        template_errors("`<p>\n x {{ a b }}</p>`"),
        ["Parser Error: Unexpected token 'b' at column 4 in [ a b ] in /w/x.ts@3:3"]
    );
    assert_eq!(
        template_errors("'<p [title]=\"a b\"></p>'"),
        ["Parser Error: Unexpected token 'b' at column 3 in [a b] in /w/x.ts@2:25"]
    );
    assert_eq!(
        template_errors("'@if (a b) {}'"),
        ["Parser Error: Unexpected token 'b' at column 3 in [a b] in /w/x.ts@2:18"]
    );
    // Escapes count as the characters of the file they take.
    assert_eq!(
        template_errors(r"'\n{{ a b }}'"),
        ["Parser Error: Unexpected token 'b' at column 4 in [ a b ] in /w/x.ts@2:15"]
    );
    // A template that is no literal has no file.
    assert_eq!(
        template_errors("'<b>' + '{{ a b }}'"),
        ["Parser Error: Unexpected token 'b' at column 4 in [ a b ] in @0:3"]
    );
}

#[test]
fn the_position_in_a_template_file() {
    let source = "import {Component} from '@angular/core';\n\
                  @Component({selector: 'x', templateUrl: './x.html'})\nexport class X {}\n";
    assert_eq!(
        errors_with(source, "22.3.0", Some("<p>\n{{ a b }}</p>")),
        ["Parser Error: Unexpected token 'b' at column 4 in [ a b ] in /w/x.html@1:0"]
    );
}

/// `host` metadata has a position of ngtsc's own, which counts from 1: the start of the object.
#[test]
fn the_position_of_a_host_counts_from_1() {
    assert_eq!(
        host_errors("{'(click)': 'act() | pipe'}", "22.3.0"),
        [
            "Parser Error: Cannot have a pipe in an action expression at column 9 in [act() | pipe] in \
          /w/x.ts@3:9\n\
          Parser Error: Unexpected end of input, expected identifier or keyword at the end of the \
          expression [act() | pipe] in /w/x.ts@3:9"
        ]
    );
    assert_eq!(
        host_errors("{'[title]': 'a | b', '(x)': 'c d'}", "22.3.0"),
        ["Parser Error: Unexpected token 'd' at column 3 in [c d] in /w/x.ts@3:9\n\
          Parser Error: Host binding expression cannot contain pipes[a | b] in /w/x.ts@3:9"]
    );
}

#[test]
fn the_linker_places_them_in_the_declaration() {
    let errors = |kind: &str, fields: &str| {
        let allocator = Allocator::default();
        let code = format!(
            "import * as i0 from \"@angular/core\";\nexport class S {{}}\n\
             S.ɵdef = i0.ɵɵngDeclare{kind}({{ minVersion: \"12.0.0\", version: \"22.3.0\", ngImport: i0, type: S, selector: \"[x]\",\n  {fields} }});\n"
        );
        link(&allocator, &code, "/w/x.mjs")
            .errors
            .iter()
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        errors("Directive", r#"host: { listeners: { "click": "a b" } }"#),
        ["Parser Error: Unexpected token 'b' at column 3 in [a b] in /w/x.mjs@3:8"]
    );
    assert_eq!(
        errors("Component", r#"template: "<p>\n {{a b}}</p>""#),
        ["Errors found in the template:\nParser Error: Unexpected token 'b' at column 3 in [a b] \
          in /w/x.mjs@3:19 (/w/x.mjs:4:20)"]
    );
}
