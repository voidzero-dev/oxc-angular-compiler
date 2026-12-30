//! JIT mode imports every component style, inline ones too, so that the build
//! tool can preprocess it. The expected decorators are the output of the
//! Angular CLI's JIT resource transformer (`createJitResourceTransformer` of
//! `@angular/build` 22.3.1).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The arguments of the `Component()` call and the resource imports, without whitespace.
fn jit(metadata: &str) -> (String, Vec<String>) {
    let source = format!(
        "import {{Component}} from '@angular/core';\nconst CSS = '.k{{}}', S: any = {{}};\n@Component({metadata}) export class A{{}}"
    );
    let options = TransformOptions { jit: true, ..Default::default() };
    let result =
        transform_angular_file(&Allocator::default(), "test.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let imports = result
        .code
        .lines()
        .filter_map(|line| line.strip_prefix("import __NG_CLI_RESOURCE__"))
        .enumerate()
        .map(|(index, line)| {
            let specifier = line.strip_prefix(&format!("{index} from \"angular:jit:")).unwrap();
            specifier.strip_suffix("\";").unwrap().to_string()
        })
        .collect();
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let start = code.find("Component(").unwrap() + "Component(".len();
    let end = code.find(")],A)").unwrap();
    (code[start..end].replace("__NG_CLI_RESOURCE__", "$"), imports)
}

#[test]
fn imports_inline_styles() {
    assert_eq!(
        jit(r#"{selector:'a',styles:['.a{b:c}', '', `.t{é:"x"}`, CSS],template:''}"#),
        (
            r#"{selector:"a",template:"",styles:[$0,$1,CSS]}"#.into(),
            vec!["style:inline;LmF7YjpjfQ==".into(), "style:inline;LnR7w6k6IngifQ==".into()]
        )
    );
    assert_eq!(
        jit("{selector:'a',template:'',styles:'.a{}'}"),
        (r#"{selector:"a",template:"",styles:[$0]}"#.into(), vec!["style:inline;LmF7fQ==".into()])
    );
    // every length of the last group
    assert_eq!(
        jit("{styles:['a','ab','abc','abcd']}"),
        (
            "{styles:[$0,$1,$2,$3]}".into(),
            vec![
                "style:inline;YQ==".into(),
                "style:inline;YWI=".into(),
                "style:inline;YWJj".into(),
                "style:inline;YWJjZA==".into(),
            ]
        )
    );
}

/// One `styles` for all of them. Two would leave the last one only.
#[test]
fn joins_inline_and_external_styles() {
    assert_eq!(
        jit(
            "{styleUrls:['./x.css','./y.css'],selector:'a',templateUrl:'./a.html',styles:['.a{}'],...S}"
        ),
        (
            r#"{selector:"a",template:$2,...S,styles:[$3,$0,$1]}"#.into(),
            vec![
                "style:file;./x.css".into(),
                "style:file;./y.css".into(),
                "template:file;./a.html".into(),
                "style:inline;LmF7fQ==".into(),
            ]
        )
    );
    assert_eq!(
        jit("{selector:'a',styles:`.a{}\n.b{}`,template:'',styleUrl:'./x.css',}"),
        (
            r#"{selector:"a",template:"",styles:[$0,$1]}"#.into(),
            vec!["style:inline;LmF7fQouYnt9".into(), "style:file;./x.css".into()]
        )
    );
    assert_eq!(
        jit("{styleUrl:'./x.css',selector:'a',templateUrl:'./a.html',}"),
        (
            r#"{selector:"a",template:$1,styles:[$0]}"#.into(),
            vec!["style:file;./x.css".into(), "template:file;./a.html".into()]
        )
    );
}

#[test]
fn keeps_styles_that_are_no_literal() {
    assert_eq!(
        jit("{selector:'a',template:'',styles:CSS}"),
        (r#"{selector:"a",template:"",styles:CSS}"#.into(), vec![])
    );
    // Also those of `styleUrls`
    assert_eq!(
        jit("{styles:[S.a],template:'',styleUrls:[S.b,'./x.css',...S.c]}"),
        (r#"{template:"",styles:[S.a,S.b,$0,...S.c]}"#.into(), vec!["style:file;./x.css".into()])
    );
}

/// An empty `styles` would win over the one of a spread.
#[test]
fn writes_no_empty_list() {
    let without_styles = [
        ("{selector:'a',styles:[],template:''}", r#"{selector:"a",template:""}"#),
        ("{selector:'a',template:'',styleUrls:[]}", r#"{selector:"a",template:""}"#),
        ("{selector:'a',template:'',styleUrls:[],}", r#"{selector:"a",template:""}"#),
        ("{styles:[],template:'',styleUrls:[],styleUrl:S.a}", r#"{template:"",styleUrl:S.a}"#),
        ("{...S,styles:[''],styleUrls:['',``]}", "{...S}"),
        // The comment at the end belongs to the object, not to a removed property.
        ("{...S, // , a\n styles:[] /* , b */, // c\n styleUrls:[], /* d */}", "{...S/*d*/}"),
        ("{styleUrls:[]}", "{}"),
        ("{ /* a */ styles:[], styleUrls:[], }", "{}"),
        ("{templateUrl:''}", r#"{templateUrl:""}"#),
    ];
    for (metadata, expected) in without_styles {
        assert_eq!(jit(metadata), (expected.into(), vec![]), "{metadata}");
    }
    // A string is a style, also when it is empty.
    assert_eq!(
        jit("{template:'',styles:''}"),
        (r#"{template:"",styles:[$0]}"#.into(), vec!["style:inline;".into()])
    );
}
