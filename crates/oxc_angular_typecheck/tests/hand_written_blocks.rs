//! Type-check blocks written by hand, checked against the real `@angular/core` and `@angular/common` typings.
//!
//! The expected codes, messages and positions are those ngtsc 22.3 reports for the same templates. Everything but the
//! typings is in memory: `cargo test -p oxc_angular_typecheck -- --ignored` after `pnpm install`, or with
//! `ANGULAR_NODE_MODULES` set to a `node_modules` directory that has them.
use std::path::Path;
use std::sync::Arc;

use oxc_angular_typecheck::{Overlay, Session, Settings, configure, query, translate};

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022", "module": "ES2022", "moduleResolution": "bundler", "lib": ["ES2022", "DOM"],
    "strict": true, "skipLibCheck": true, "experimentalDecorators": true, "types": []
  },
  "files": ["app.ts"]
}"#;

const SELECT: &str = r"
import {Directive, input} from '@angular/core';
export interface Named { name: string }
@Directive({selector: '[appSelect]'})
export class GenericSelect<T extends Named> {
  readonly appSelect = input.required<T>();
  readonly compare = input<(a: T, b: T) => boolean>(() => false);
}
";

const APP: &str = r#"
import {NgFor, NgIf} from '@angular/common';
import {Component, signal} from '@angular/core';
import {GenericSelect, type Named} from './select';
interface User extends Named { address?: {city: string} }
@Component({
  selector: 'app-loops',
  imports: [NgFor, NgIf],
  template: `<li *ngFor="let user of users"><b *ngIf="user.address">{{ user.address.city }}{{ user.address.zip }}</b>{{ user.nmae }}</li>`,
})
export class Loops {
  users: User[] = [];
}
@Component({
  selector: 'app-generics',
  imports: [GenericSelect],
  template: `<span [appSelect]="first" [compare]="compareNames"></span>{{ count }}{{ first.address }}`,
})
export class Generics {
  first!: User;
  readonly count = signal(0);
  compareNames(a: User, b: string): boolean {
    return a.name === b;
  }
}
"#;

/// `⟨text⟩` becomes the span comment of the first `text` in the source, and `⟨text@context⟩` that of the `text` at the
/// start of the first `context`.
const BLOCKS: &str = r#"
import * as i0 from './app';
import * as i1 from '@angular/core';
import * as i2 from '@angular/common';
import * as i3 from './select';
const _ctor1: <T = any, U extends i1.NgIterable<T> = i1.NgIterable<T>>(init: Pick<i2.NgForOf<T, U>, "ngForOf" | "ngForTrackBy" | "ngForTemplate">) => i2.NgForOf<T, U> = null!;
const _ctor2: <T = unknown>(init: Pick<i2.NgIf<T>, "ngIf" | "ngIfThen" | "ngIfElse">) => i2.NgIf<T> = null!;
const _ctor3: <T extends i3.Named = any>(init: i1.ɵUnwrapDirectiveSignalInputs<i3.GenericSelect<T>, "appSelect" | "compare">) => i3.GenericSelect<T> = null!;

/*tcb1*/
function _tcb1(this: i0.Loops) {
  var _t1 = _ctor1({ "ngForOf": ((this).users), "ngForTrackBy": 0 as any, "ngForTemplate": 0 as any }) /*D:ignore*/;
  _t1.ngForOf ⟨ngFor⟩ = ((this).users ⟨users"@users"⟩);
  var _t2 = null! as any;
  if (i2.NgForOf.ngTemplateContextGuard(_t1, _t2) /*D:ignore*/) {
    var _t3 = _t2.$implicit;
    var _t4 = _ctor2({ "ngIf": ((_t3).address), "ngIfThen": 0 as any, "ngIfElse": 0 as any }) /*D:ignore*/;
    _t4.ngIf ⟨ngIf⟩ = ((_t3).address ⟨user.address⟩);
    if ((_t3).address) {
      "" + ((((_t3).address ⟨user.address⟩).city ⟨city }}@city }}⟩) ⟨user.address.city⟩);
      "" + ((((_t3).address ⟨user.address⟩).zip ⟨zip⟩) ⟨user.address.zip⟩);
    }
    "" + ((_t3).nmae ⟨nmae⟩);
  }
}
/*tcb2*/
function _tcb2(this: i0.Generics) {
  var _t1 = _ctor3({ "appSelect": ((this).first), "compare": ((this).compareNames) }) /*D:ignore*/;
  var _t2 = null! as (typeof _t1)["appSelect"];
  _t2[i1.ɵINPUT_SIGNAL_BRAND_WRITE_TYPE] ⟨appSelect@appSelect]="first⟩ = ((this).first);
  var _t3 = null! as (typeof _t1)["compare"];
  _t3[i1.ɵINPUT_SIGNAL_BRAND_WRITE_TYPE] ⟨compare@compare]=⟩ = ((this).compareNames);
  "" + ((this).count ⟨count@count }}⟩);
  "" + ((this).first.address ⟨first.address⟩);
}
"#;

fn with_spans(blocks: &str) -> String {
    let mut out = String::new();
    let mut rest = blocks;
    while let Some((before, tail)) = rest.split_once('⟨') {
        let (marker, tail) = tail.split_once('⟩').unwrap();
        let (text, context) = marker.split_once('@').unwrap_or((marker, marker));
        let start = APP.find(context).unwrap_or_else(|| panic!("{context} is not in the source"));
        let text = text.trim_end_matches([' ', '}', '"']);
        out.push_str(&format!("{before}/*{start},{}*/", start + text.len()));
        rest = tail;
    }
    out.push_str(rest);
    out
}

#[test]
#[ignore = "needs an installed @angular/core"]
fn reports_what_ngtsc_reports() {
    let node_modules = std::env::var("ANGULAR_NODE_MODULES").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../napi/angular-compiler/e2e/compare/node_modules")
            .to_string()
    });
    let root = Path::new(&node_modules).canonicalize().unwrap();
    // A directory next to `node_modules` that does not exist, so that packages resolve from there.
    let root = format!("{}/typecheck-spike", root.parent().unwrap().display());
    let file = |name: &str| format!("{root}/{name}");

    let settings = Settings { checkers: Some(2), fast: false };
    configure(settings);
    let overlay = Overlay::default();
    overlay.set(&file("tsconfig.json"), TSCONFIG);
    overlay.set(&file("select.ts"), SELECT);
    overlay.set(&file("app.ts"), APP);
    overlay.set(&file("app.ngtypecheck.ts"), &with_spans(BLOCKS));
    let mut session = Session::open(&file("tsconfig.json"), Arc::new(overlay), settings).unwrap();

    let report = |session: &Session| -> Vec<String> {
        session
            .diagnostics(&session.source_files())
            .iter()
            .filter_map(|diagnostic| {
                let location = translate::translate(diagnostic)?;
                Some(format!(
                    "TS{} {} `{}`: {}",
                    diagnostic.code(),
                    location.id,
                    &APP[location.start as usize..location.end as usize],
                    translate::message_text(diagnostic).replace('\n', " |"),
                ))
            })
            .collect()
    };
    let expected = [
        "TS2339 tcb1 `zip`: Property 'zip' does not exist on type '{ city: string; }'.",
        "TS2339 tcb1 `nmae`: Property 'nmae' does not exist on type 'User'.",
        "TS2322 tcb2 `compare`: Type '(a: User, b: string) => boolean' is not assignable to type '(a: User, b: User) => boolean'. |  Types of parameters 'b' and 'b' are incompatible. |    Type 'User' is not assignable to type 'string'.",
    ];
    assert_eq!(report(&session), expected);

    // What NG8109 and NG8102 ask.
    {
        let program = session.program();
        let shim = program.get_source_file(&file("app.ngtypecheck.ts")).unwrap();
        let ctx = tsrs_compiler::Context::default();
        let mut checker = program.get_type_checker_for_file_exclusive(&ctx, shim);
        let mut facts = |text: &str| {
            let start = APP.find(text).unwrap() as u32;
            let end = start + text.trim_end_matches([' ', '}']).len() as u32;
            let node = query::node_with_span(shim, (start, end)).unwrap();
            (query::type_text(&mut checker, node), query::type_facts(&mut checker, node))
        };
        let (text, count) = facts("count }}");
        assert_eq!(text, "WritableSignal<number>");
        assert!(count.is_signal && count.has_call_signatures && !count.is_nullable);
        assert!(facts("first.address").1.is_nullable);
        assert!(!facts("user.address.city").1.is_nullable);
    }

    // An edit that fixes one template error and leaves the imports alone keeps the program.
    let fixed = with_spans(BLOCKS).replace(".nmae ", ".name ");
    assert!(session.overlay().set(&file("app.ngtypecheck.ts"), &fixed));
    let stats = session.update(&[&file("app.ngtypecheck.ts")]);
    assert_eq!((stats.reused, stats.rebuilt), (1, false));
    assert_eq!(report(&session), [expected[0], expected[2]]);

    // A new import builds the program again from the cached files.
    let imported =
        format!("import * as i4 from 'rxjs';\n{fixed}\nnull! as i4.Observabel<string>;\n");
    session.overlay().set(&file("app.ngtypecheck.ts"), &imported);
    let stats = session.update(&[&file("app.ngtypecheck.ts")]);
    assert!(stats.rebuilt);
    assert_eq!(report(&session), [expected[0], expected[2]]);
    session.close();
}
