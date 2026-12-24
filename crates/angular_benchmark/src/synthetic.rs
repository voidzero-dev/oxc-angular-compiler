//! Inputs that grow in one dimension at a time, to show work that grows faster
//! than its input.

use std::fmt::Write as _;

use crate::corpus::Input;

/// Which entry point a shape is measured through.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Through {
    Transform,
    Link,
    Optimize,
    Style,
    DtsInject,
}

/// An input of size `n`: `n` copies of one construct.
pub struct Shape {
    pub name: &'static str,
    pub through: Through,
    pub build: fn(usize) -> String,
    /// The size a run ends at. Smaller for a shape that nests.
    pub largest: usize,
}

impl Shape {
    pub fn input(&self, n: usize) -> Input {
        let extension = match self.through {
            Through::Transform => "component.ts",
            Through::Link | Through::Optimize => "mjs",
            Through::Style => "css",
            Through::DtsInject => "d.ts",
        };
        Input::new(format!("/synthetic/{}-{n}.{extension}", self.name), (self.build)(n))
    }
}

/// `n` lines of `line(i)`.
fn lines(n: usize, line: impl Fn(usize) -> String) -> String {
    let mut text = String::new();
    for i in 0..n {
        text.push_str(&line(i));
        text.push('\n');
    }
    text
}

fn component(template: &str) -> String {
    component_with(template, "", "", "")
}

/// A component with `template`, more `@Component` properties, class members and
/// code before the class.
fn component_with(template: &str, metadata: &str, members: &str, before: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n{before}\n@Component({{\n  selector: \
         'app-root',\n  template: `{template}`,\n{metadata}}})\nexport class AppComponent {{\n\
         {members}}}\n"
    )
}

fn nested(n: usize, open: &str, inner: &str, close: &str) -> String {
    let mut text = open.repeat(n);
    text.push_str(inner);
    text.push_str(&close.repeat(n));
    text
}

fn transform(name: &'static str, build: fn(usize) -> String) -> Shape {
    Shape { name, through: Through::Transform, build, largest: 1600 }
}

pub fn shapes() -> Vec<Shape> {
    let nests = |shape: Shape| Shape { largest: 320, ..shape };
    vec![
        nests(transform("nested-elements", |n| component(&nested(n, "<div>", "x", "</div>")))),
        nests(transform("nested-if", |n| {
            component(&nested(n, "@if (a) {<b>{{ a }}</b>", "x", "}"))
        })),
        nests(transform("nested-for", |n| {
            component(&nested(n, "@for (x of x.items; track x) {<b>{{ x.y }}</b>", "x", "}"))
        })),
        nests(transform("nested-listeners", |n| {
            component(&nested(n, "@if (a; as b) {<b (click)=\"f(b)\"></b>", "x", "}"))
        })),
        transform("sibling-elements", |n| component(&lines(n, |i| format!("<p>text {i}</p>")))),
        transform("interpolations", |n| component(&lines(n, |i| format!("<p>{{{{ v{i} }}}}</p>")))),
        transform("one-text", |n| component(&lines(n, |i| format!("{{{{ v{i} }}}}")))),
        transform("property-bindings", |n| {
            component(&lines(n, |i| {
                format!("<p [title]=\"a.b{i}\" [class.on]=\"c{i}\" [style.width.px]=\"w\"></p>")
            }))
        }),
        transform("bindings-on-one-element", |n| {
            component(&format!("<x-a {}></x-a>", lines(n, |i| format!("[p{i}]=\"a.b{i}\""))))
        }),
        transform("attributes-on-one-element", |n| {
            component(&format!("<x-a {}></x-a>", lines(n, |i| format!("a{i}=\"v{i}\""))))
        }),
        transform("classes-on-one-element", |n| {
            component(&format!("<p class=\"{}\"></p>", lines(n, |i| format!("c-{i}"))))
        }),
        transform("distinct-attributes", |n| {
            component(&lines(n, |i| format!("<p class=\"c-{i}\" title=\"t{i}\"></p>")))
        }),
        transform("listeners", |n| {
            component(&lines(n, |i| format!("<button (click)=\"on{i}($event, a)\">b</button>")))
        }),
        transform("two-way", |n| {
            component(&lines(n, |i| format!("<input [(ngModel)]=\"m.v{i}\">")))
        }),
        transform("pipes", |n| {
            component(&lines(n, |i| format!("<p>{{{{ v{i} | date: 'short' }}}}</p>")))
        }),
        transform("pipe-chain", |n| {
            let pipes = lines(n.min(600), |i| format!("| p{i}"));
            component(&format!("<p>{{{{ v {pipes} }}}}</p>"))
        }),
        transform("literals", |n| {
            component(&lines(n, |i| {
                format!("<p [a]=\"[v{i}, {i}]\" [b]=\"{{ k{i}: v{i}, c: 1 }}\"></p>")
            }))
        }),
        transform("i18n-messages", |n| {
            component(&lines(n, |i| {
                format!("<p i18n=\"m{i}|d{i}\">Hello <b>{{{{ name{i} }}}}</b> you {i}</p>")
            }))
        }),
        transform("i18n-attributes", |n| {
            component(&lines(n, |i| format!("<p title=\"Title {i}\" i18n-title>x</p>")))
        }),
        transform("i18n-one-message", |n| {
            component(&format!(
                "<p i18n>{}</p>",
                lines(n, |i| format!("a <b>{{{{ name{i} }}}}</b> t{i}"))
            ))
        }),
        transform("icu-cases", |n| {
            component(&format!(
                "<p i18n>{{count, plural, {} other {{many}}}}</p>",
                lines(n, |i| format!("={i} {{ {i} items <b>{{{{ x{i} }}}}</b> }}"))
            ))
        }),
        transform("for-blocks", |n| {
            component(&lines(n, |i| {
                format!(
                    "@for (item of items{i}; track item.id) {{ <p (click)=\"f(item, $index)\">\
                     {{{{ item.name }}}}</p> }} @empty {{ none }}"
                )
            }))
        }),
        transform("if-blocks", |n| {
            component(&lines(n, |i| {
                format!("@if (a{i}; as v) {{ <p>{{{{ v }}}}</p> }} @else {{ <i>no</i> }}")
            }))
        }),
        transform("ng-templates", |n| {
            component(&lines(n, |i| {
                format!("<li *ngFor=\"let x of xs{i}; let j = index\">{{{{ x }}}} {{{{ j }}}}</li>")
            }))
        }),
        transform("switch-cases", |n| {
            component(&format!(
                "@switch (v) {{ {} }}",
                lines(n, |i| format!("@case ({i}) {{ <p>{i}</p> }}"))
            ))
        }),
        transform("defer-blocks", |n| {
            component(&lines(n, |i| {
                format!("@defer (when a{i}) {{ <p>{i}</p> }} @placeholder {{ <i>p</i> }}")
            }))
        }),
        transform("let-declarations", |n| {
            component(&lines(n, |i| format!("@let l{i} = a{i} + 1; <p>{{{{ l{i} }}}}</p>")))
        }),
        transform("let-chain", |n| {
            component(&lines(n, |i| {
                format!("@let l{} = l{i} + 1; <p (click)=\"f(l{i})\"></p>", i + 1)
            }))
        }),
        transform("template-references", |n| {
            component(&lines(n, |i| {
                format!("<input #r{i}><b (click)=\"f(r{i}.value)\">{{{{ r{i}.value }}}}</b>")
            }))
        }),
        transform("else-templates", |n| {
            component(&lines(n, |i| {
                format!(
                    "<b *ngIf=\"a; else r{i}\"></b><ng-template #r{i}><i>{{{{ v{i} }}}}</i></ng-template>"
                )
            }))
        }),
        transform("viewport-triggers", |n| {
            component(&lines(n, |i| {
                format!("<b #r{i}></b>@defer (on viewport(r{i})) {{ <p>{i}</p> }}")
            }))
        }),
        transform("arrow-functions", |n| {
            component(&lines(n, |i| format!("<b [a]=\"(x) => x + v{i}\"></b>")))
        }),
        transform("ng-content", |n| {
            component(&lines(n, |i| format!("<ng-content select=\"[s{i}]\"></ng-content>")))
        }),
        transform("safe-reads", |n| {
            component(&lines(n, |i| format!("<p>{{{{ a?.b{i}?.c?.d() }}}}</p>")))
        }),
        transform("plain-text", |n| {
            component(&lines(n, |i| format!("Some words of text, and more of it: {i}")))
        }),
        transform("inline-styles", |n| {
            let css = lines(n, |i| {
                format!(".c-{i} > a:hover, :host(.x) .d-{i} {{ color: red; margin: 0 {i}px }}")
            });
            component_with("<p></p>", &format!("  styles: [`{css}`],\n"), "", "")
        }),
        transform("imported-directives", |n| {
            let names = lines(n, |i| format!("Dir{i},"));
            let imports = lines(n, |i| format!("import {{ Dir{i} }} from './dir-{i}';"));
            component_with("<p></p>", &format!("  imports: [{names}],\n"), "", &imports)
        }),
        transform("providers", |n| {
            let providers =
                lines(n, |i| format!("{{ provide: TOKEN_{i}, useFactory: () => make({i}) }},"));
            let tokens = lines(n, |i| format!("const TOKEN_{i} = new Token({i});"));
            component_with("<p></p>", &format!("  providers: [{providers}],\n"), "", &tokens)
        }),
        transform("inputs-and-outputs", |n| {
            let members = lines(n, |i| {
                format!(
                    "  @Input() in{i}: string;\n  @Output() out{i} = new EventEmitter();\n  \
                     s{i} = input<number>({i});"
                )
            });
            component_with(
                "<p></p>",
                "",
                &members,
                "import { Input, Output, EventEmitter, input } from '@angular/core';",
            )
        }),
        transform("host-bindings", |n| {
            let members = lines(n, |i| {
                format!(
                    "  @HostBinding('class.c{i}') c{i} = true;\n  @HostListener('ev{i}', \
                     ['$event']) on{i}(e) {{}}"
                )
            });
            component_with(
                "<p></p>",
                "",
                &members,
                "import { HostBinding, HostListener } from '@angular/core';",
            )
        }),
        transform("queries", |n| {
            let members =
                lines(n, |i| format!("  @ViewChild('r{i}') q{i};\n  t{i} = viewChildren('s{i}');"));
            component_with(
                "<p></p>",
                "",
                &members,
                "import { ViewChild, viewChildren } from '@angular/core';",
            )
        }),
        transform("constructor-parameters", |n| {
            let imports = lines(n, |i| format!("import {{ Service{i} }} from './service-{i}';"));
            let params = lines(n, |i| format!("private s{i}: Service{i},"));
            component_with("<p></p>", "", &format!("  constructor({params}) {{}}\n"), &imports)
        }),
        transform("components-in-one-file", |n| {
            let mut text = String::from(
                "import { Component, Input } from '@angular/core';\nimport { Dep } from './dep';\n",
            );
            for i in 0..n {
                write!(
                    text,
                    "@Component({{ selector: 'c-{i}', imports: [Dep], template: '<p class=\"x{i}\">\
                     {{{{ a | p }}}}</p>', styles: ['.a{i} {{ color: red }}'] }})\nexport class C{i} \
                     {{ @Input() a; constructor(private dep: Dep) {{}} }}\n"
                )
                .expect("a String takes it");
            }
            text
        }),
        transform("errors-in-one-file", |n| {
            let mut text = String::from("import { Component } from '@angular/core';\n");
            for i in 0..n {
                writeln!(
                    text,
                    "@Component({{ selector: {i}, template: '' }})\nexport class C{i} {{}}"
                )
                .expect("a String takes it");
            }
            text
        }),
        transform("injectables-in-one-file", |n| {
            let mut text = String::from("import { Injectable } from '@angular/core';\n");
            for i in 0..n {
                writeln!(
                    text,
                    "@Injectable({{ providedIn: 'root' }})\nexport class S{i} {{ constructor(private \
                     s: S0) {{}} }}"
                )
                .expect("a String takes it");
            }
            text
        }),
        transform("classes-in-functions", |n| {
            let mut text = String::from("import { Component, NgModule } from '@angular/core';\n");
            for i in 0..n {
                writeln!(
                    text,
                    "export function f{i}() {{\n  class Service {{}}\n  const selector = 'c{i}';\n  \
                     @Component({{ selector, template: '' }})\n  class C {{ constructor(private s: \
                     Service) {{}} }}\n  @NgModule({{ declarations: [C], exports: [C] }})\n  class \
                     M {{}}\n  return M;\n}}"
                )
                .expect("a String takes it");
            }
            text
        }),
        transform("code-around-one-component", |n| {
            let code = lines(n, |i| {
                format!(
                    "export function helper{i}(a: number, b: string) {{\n  const c = a + {i};\n  \
                     return b.repeat(c).split('').map((d) => d + c);\n}}"
                )
            });
            component_with("<p></p>", "", "", &code)
        }),
        Shape {
            name: "partial-declarations",
            through: Through::Link,
            largest: 1600,
            build: |n| {
                let mut text = String::from("import * as i0 from '@angular/core';\n");
                for i in 0..n {
                    write!(
                        text,
                        "class D{i} {{\n  static ɵfac = i0.ɵɵngDeclareFactory({{ minVersion: \
                         \"12.0.0\", version: \"22.3.0\", ngImport: i0, type: D{i}, deps: [{{ token: \
                         i0.ElementRef }}], target: i0.ɵɵFactoryTarget.Directive }});\n  static ɵdir = \
                         i0.ɵɵngDeclareDirective({{ minVersion: \"14.0.0\", version: \"22.3.0\", type: \
                         D{i}, isStandalone: true, selector: \"[d{i}]\", inputs: {{ a: \"a\" }}, \
                         ngImport: i0 }});\n}}\ni0.ɵɵngDeclareClassMetadata({{ minVersion: \
                         \"12.0.0\", version: \"22.3.0\", ngImport: i0, type: D{i}, decorators: [{{ \
                         type: Directive, args: [{{ selector: '[d{i}]' }}] }}] }});\n"
                    )
                    .expect("a String takes it");
                }
                text
            },
        },
        Shape {
            name: "partial-components",
            through: Through::Link,
            largest: 1600,
            build: |n| {
                let mut text = String::from("import * as i0 from '@angular/core';\n");
                for i in 0..n {
                    write!(
                        text,
                        "class C{i} {{\n  static ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: \
                         \"17.0.0\", version: \"22.3.0\", type: C{i}, isStandalone: true, selector: \
                         \"c-{i}\", ngImport: i0, template: '<p class=\"x{i}\">{{{{ a }}}}</p>', \
                         isInline: true, styles: [\".a{i} {{ color: red }}\"] }});\n}}\n"
                    )
                    .expect("a String takes it");
                }
                text
            },
        },
        Shape {
            name: "partial-components-with-errors",
            through: Through::Link,
            largest: 1600,
            build: |n| {
                let mut text = String::from("import * as i0 from '@angular/core';\n");
                for i in 0..n {
                    write!(
                        text,
                        "class C{i} {{\n  static ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: \
                         \"17.0.0\", version: \"22.3.0\", type: C{i}, isStandalone: true, selector: \
                         \"c-{i}\", ngImport: i0, template: '<p class=\"x{i}\">{{{{ a b }}}}</p>', \
                         isInline: true, styles: [\".a{i} {{ color: red }}\"] }});\n}}\n"
                    )
                    .expect("a String takes it");
                }
                text
            },
        },
        Shape {
            name: "static-members",
            through: Through::Optimize,
            largest: 1600,
            build: |n| {
                let mut text = String::from("import * as i0 from '@angular/core';\n");
                for i in 0..n {
                    write!(
                        text,
                        "class D{i} {{\n  static ɵfac = function D{i}_Factory(t) {{ return new (t || \
                         D{i})(); }};\n  static ɵdir = i0.ɵɵdefineDirective({{ type: D{i} }});\n}}\n(() \
                         => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && \
                         i0.ɵsetClassMetadata(D{i}, [{{ type: Directive }}], null, null); }})();\nvar \
                         E{i};\n(function (E{i}) {{\n  E{i}[E{i}[\"A\"] = 0] = \"A\";\n}})(E{i} || \
                         (E{i} = {{}}));\nconst v{i} = make({i});\n"
                    )
                    .expect("a String takes it");
                }
                text
            },
        },
        Shape {
            name: "css-rules",
            through: Through::Style,
            largest: 6400,
            build: |n| {
                lines(n, |i| {
                    format!(
                        ".c-{i} > a:hover, :host(.x) .d-{i} {{ color: red; margin: 0 {i}px }}\n\
                         /* note {i} */\n@media (min-width: {i}px) {{ .m {{ top: 0 }} }}"
                    )
                })
            },
        },
        Shape {
            name: "css-selectors-in-one-rule",
            through: Through::Style,
            largest: 6400,
            build: |n| {
                format!("{} .z {{ color: red }}", lines(n, |i| format!(".c-{i} .d:not(.e-{i}),")))
            },
        },
        Shape {
            name: "css-one-compound-selector",
            through: Through::Style,
            largest: 6400,
            build: |n| format!("{} {{ color: red }}", lines(n, |i| format!(".c-{i} >"))),
        },
        Shape {
            name: "css-nested-rules",
            through: Through::Style,
            largest: 200,
            build: |n| nested(n, ".a { color: red; ", ".b { top: 0 }", "}"),
        },
        Shape {
            name: "css-host-context",
            through: Through::Style,
            largest: 6400,
            build: |n| {
                lines(n, |i| {
                    format!(":host-context(.t{i}):host(.a, .b) ::ng-deep .c{i} {{ top: 0 }}")
                })
            },
        },
        Shape {
            name: "css-keyframes",
            through: Through::Style,
            largest: 1600,
            build: |n| {
                lines(n, |i| {
                    format!(
                        "@keyframes k{i} {{ from {{ top: 0 }} to {{ top: 1px }} }}\n.a{i} {{ \
                         animation: k{i} 1s, other 2s; }}"
                    )
                })
            },
        },
        Shape {
            name: "css-in-one-comment",
            through: Through::Style,
            largest: 6400,
            build: |n| format!("/* {} */ .a {{ top: 0 }}", "comment text\n".repeat(n)),
        },
        Shape {
            name: "declared-classes",
            through: Through::DtsInject,
            largest: 1600,
            build: |n| {
                lines(n, |i| {
                    format!("export declare class D{i} {{\n    a: string;\n    f(): void;\n}}")
                })
            },
        },
    ]
}
