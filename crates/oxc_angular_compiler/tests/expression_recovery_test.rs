//! The expressions that are left of templates with errors, and where they are.
//!
//! The type checker still checks them, and its blocks hold their spans. The expected values were
//! printed from Angular's `parseTemplate`. They count UTF-16 units.

use oxc_allocator::Allocator;
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, LiteralMapKey, LiteralMapPropertyKey, TemplateLiteral,
};
use oxc_angular_compiler::ast::r3::{R3Node, R3TemplateAttr};
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::transform::html_to_r3::{HtmlToR3Transform, TransformOptions};

const CASES: &[(&str, &str)] = &[
    // What an error skips is a part of the expression that is missing.
    (
        "{{ a + * b }}",
        "Interpolation(0-13)[Binary(3-10)[PropertyRead(3-4):a(3-4)[(3-3)] EmptyExpr(7-10)]]",
    ),
    (
        "{{ a ? b }}",
        "Interpolation(0-11)[Conditional(3-8)[PropertyRead(3-4):a(3-4)[(3-3)] PropertyRead(7-8):b(7-8)[(6-7)] EmptyExpr(3-8)]]",
    ),
    (
        "{{ a ? : b }}",
        "Interpolation(0-13)[Conditional(3-10)[PropertyRead(3-4):a(3-4)[(3-3)] EmptyExpr(7-10) EmptyExpr(3-10)]]",
    ),
    ("{{ a. }}", "Interpolation(0-8)[PropertyRead(3-5):(5-5)[PropertyRead(3-4):a(3-4)[(3-3)]]]"),
    (
        "{{ a?. + b }}",
        "Interpolation(0-13)[SafePropertyRead(3-10):(7-10)[PropertyRead(3-4):a(3-4)[(3-3)]]]",
    ),
    ("{{ a.#b }}", "Interpolation(0-10)[PropertyRead(3-7):(5-7)[PropertyRead(3-4):a(3-4)[(3-3)]]]"),
    (
        "{{ a[] }}",
        "Interpolation(0-9)[KeyedRead(3-6)[PropertyRead(3-4):a(3-4)[(3-3)] EmptyExpr(5-5)]]",
    ),
    (
        "{{ a[b. }}",
        "Interpolation(0-10)[KeyedRead(3-7)[PropertyRead(3-4):a(3-4)[(3-3)] PropertyRead(5-7):(7-7)[PropertyRead(5-6):b(5-6)[(5-5)]]]]",
    ),
    ("{{ a?.[b] = c }}", "Interpolation(0-16)[EmptyExpr(3-13)]"),
    ("{{ a = b }}", "Interpolation(0-11)[EmptyExpr(3-8)]"),
    (
        "{{ fn(a, }}",
        "Interpolation(0-11)[Call(3-8)[PropertyRead(3-5):fn(3-5)[(3-3)] PropertyRead(6-7):a(6-7)[(6-6)] EmptyExpr(8-8)](6-8)]",
    ),
    (
        "{{ fn(a b) }}",
        "Interpolation(0-13)[Call(3-9)[PropertyRead(3-5):fn(3-5)[(3-3)] PropertyRead(6-7):a(6-7)[(6-6)]](6-8)]",
    ),
    (
        "{{ (a b) + 1 }}",
        "Interpolation(0-15)[Binary(3-12)[ParenthesizedExpression(3-8)[PropertyRead(4-5):a(4-5)[(4-4)]] LiteralPrimitive(11-12)]]",
    ),
    ("{{ [a b] }}", "Interpolation(0-11)[LiteralArray(3-8)[PropertyRead(4-5):a(4-5)[(4-4)]]]"),
    (
        "{{ {a b} }}",
        "Interpolation(0-11)[LiteralMap(3-8){a(4-5)}[PropertyRead(4-5):a(4-5)[(4-5)]]]",
    ),
    ("{{ {1: a} }}", "Interpolation(0-12)[LiteralMap(3-9){(4-8)}[PropertyRead(4-8):(4-8)[(4-8)]]]"),
    (
        "{{ {`k`: a} }}",
        "Interpolation(0-14)[LiteralMap(3-11){k(4-7)}[PropertyRead(9-10):a(9-10)[(8-9)]]]",
    ),
    (
        r#"<p [a]="{}`t${b}`"></p>"#,
        "TaggedTemplateLiteral(8-17)[LiteralMap(8-10){} TemplateLiteral(10-17)`t(10-12) (16-17)`[PropertyRead(14-15):b(14-15)[(14-14)]]]",
    ),
    (
        r#"<p [a]="{`t${b}u${b}`"></p>"#,
        "TaggedTemplateLiteral(8-21)[LiteralMap(8-15){t(9-11)}[EmptyExpr(14-14)] TemplateLiteral(15-21)`u(15-16) (20-21)`[PropertyRead(18-19):b(18-19)[(18-18)]]]",
    ),
    ("{{ a |   }}", "Interpolation(0-11)[BindingPipe(3-9):(9-9)[PropertyRead(3-4):a(3-4)[(3-3)]]]"),
    (
        "{{ (a | ) + b }}",
        "Interpolation(0-16)[Binary(3-13)[ParenthesizedExpression(3-9)[BindingPipe(4-7):(6-6)[PropertyRead(4-5):a(4-5)[(4-4)]]] PropertyRead(12-13):b(12-13)[(11-12)]]]",
    ),
    ("{{ `a${}b` }}", "Interpolation(0-13)[TemplateLiteral(3-10)`a(3-5) b(8-10)`[EmptyExpr(7-7)]]"),
    (
        "{{ `a${b` }}",
        "Interpolation(0-12)[TemplateLiteral(3-10)`a(3-5)`[PropertyRead(7-8):b(7-8)[(7-7)]]]",
    ),
    (
        "{{ (a, 1) => a }}",
        "Interpolation(0-17)[ParenthesizedExpression(3-9)[PropertyRead(4-5):a(4-5)[(4-4)]]]",
    ),
    ("{{ /a/gg }}", "Interpolation(0-11)[RegularExpressionLiteral(1-8)]"),
    ("{{ a b }}", "Interpolation(0-9)[PropertyRead(3-4):a(3-4)[(3-3)]]"),
    ("{{ }}", "Interpolation(0-5)[EmptyExpr(2-3)]"),
    ("{{ // c }}{{ a }}", "Interpolation(0-17)[PropertyRead(13-14):a(13-14)[(13-13)]]"),
    // Behind a unary operator Angular reads a token too many: it then ends one before the text.
    (
        r#"<p [a]="-a ** b"></p>"#,
        "Binary(7-8)[Unary(8-10)[PropertyRead(9-10):a(9-10)[(9-9)]] EmptyExpr(7-7)]",
    ),
    // A missing expression.
    (r#"<p (a)=""></p>"#, "LiteralPrimitive(8-13)"),
    (r#"<p [a]=""></p>"#, "EmptyExpr(8-8)"),
    (r#"<p *a="b |  ; c"></p>"#, "BindingPipe(7-12):(12-12)[PropertyRead(7-8):b(7-8)[(7-7)]]"),
    // Angular adds the index in the text after its entities are read, in UTF-16 units.
    (
        r#"<p [a]="'&nbsp;' + b"></p>"#,
        "Binary(8-15)[LiteralPrimitive(8-11) PropertyRead(14-15):b(14-15)[(13-14)]]",
    ),
    (
        r#"<p [a]="b &amp;&amp; 'é' + c"></p>"#,
        "Binary(8-20)[PropertyRead(8-9):b(8-9)[(8-8)] Binary(13-20)[LiteralPrimitive(13-16) PropertyRead(19-20):c(19-20)[(18-19)]]]",
    ),
    (
        "{{ '&nbsp;' + b }}",
        "Interpolation(0-13)[Binary(3-10)[LiteralPrimitive(3-6) PropertyRead(9-10):b(9-10)[(8-9)]]]",
    ),
    (
        r#"<p (a)="'&nbsp;é' + ((x) => x)"></p>"#,
        "Binary(8-25)[LiteralPrimitive(8-12) ParenthesizedExpression(15-25)[ArrowFunction(16-24)(x(17-18))[PropertyRead(23-24):x(23-24)[(22-23)]]]]",
    ),
    ("é {{ /x/ }}", "Interpolation(0-11)[RegularExpressionLiteral(1-8)]"),
    (
        r#"<p *a="'&nbsp;' + b"></p>"#,
        "Binary(7-14)[LiteralPrimitive(7-10) PropertyRead(13-14):b(13-14)[(12-13)]]",
    ),
    // An escape character at the end moves Angular past it.
    (r#"<p *a="'\"></p>"#, r#"EmptyExpr(10-10)"#),
    (
        r#"<p [a]="b + 'é\"></p>"#,
        r#"Binary(8-16)[PropertyRead(8-9):b(8-9)[(8-8)] EmptyExpr(16-16)]"#,
    ),
    (
        r#"<p (a)="b('&nbsp;\"></p>"#,
        r#"Call(8-14)[PropertyRead(8-9):b(8-9)[(8-8)] EmptyExpr(14-14)](14-14)"#,
    ),
    (r#"<p [a]="`b\"></p>"#, r#"EmptyExpr(12-12)"#),
    (r#"<p *a="'&nbsp;\"></p>"#, r#"EmptyExpr(11-11)"#),
];

struct Printer<'s> {
    template: &'s str,
}

impl Printer<'_> {
    fn unit(&self, at: u32) -> usize {
        self.template[..at as usize].encode_utf16().count()
    }

    fn span(&self, span: AbsoluteSourceSpan) -> String {
        format!("({}-{})", self.unit(span.start), self.unit(span.end))
    }

    fn list(&self, expressions: &[&AngularExpression<'_>]) -> String {
        let expressions: Vec<_> = expressions.iter().map(|it| self.expression(it)).collect();
        if expressions.is_empty() { String::new() } else { format!("[{}]", expressions.join(" ")) }
    }

    fn template_literal(&self, it: &TemplateLiteral<'_>) -> String {
        let elements = it.elements.iter();
        let elements = elements.map(|it| format!("{}{}", it.text, self.span(it.source_span)));
        let elements = elements.collect::<Vec<_>>().join(" ");
        format!("`{elements}`{}", self.list(&it.expressions.iter().collect::<Vec<_>>()))
    }

    fn expression(&self, expression: &AngularExpression<'_>) -> String {
        use AngularExpression as E;
        let (kind, rest) = match expression {
            E::ImplicitReceiver(_) => ("", String::new()),
            E::Empty(_) => ("EmptyExpr", String::new()),
            E::LiteralPrimitive(_) => ("LiteralPrimitive", String::new()),
            E::RegularExpressionLiteral(_) => ("RegularExpressionLiteral", String::new()),
            E::Interpolation(it) => {
                ("Interpolation", self.list(&it.expressions.iter().collect::<Vec<_>>()))
            }
            E::PropertyRead(it) => {
                let name = format!(":{}{}", it.name, self.span(it.name_span));
                ("PropertyRead", name + &self.list(&[&it.receiver]))
            }
            E::SafePropertyRead(it) => {
                let name = format!(":{}{}", it.name, self.span(it.name_span));
                ("SafePropertyRead", name + &self.list(&[&it.receiver]))
            }
            E::BindingPipe(it) => {
                let name = format!(":{}{}", it.name, self.span(it.name_span));
                let exp = std::iter::once(&it.exp).chain(&it.args).collect::<Vec<_>>();
                ("BindingPipe", name + &self.list(&exp))
            }
            E::Binary(it) => ("Binary", self.list(&[&it.left, &it.right])),
            E::Unary(it) => ("Unary", self.list(&[&it.expr])),
            E::Conditional(it) => {
                ("Conditional", self.list(&[&it.condition, &it.true_exp, &it.false_exp]))
            }
            E::KeyedRead(it) => ("KeyedRead", self.list(&[&it.receiver, &it.key])),
            E::Call(it) => {
                let parts = std::iter::once(&it.receiver).chain(&it.args).collect::<Vec<_>>();
                ("Call", self.list(&parts) + &self.span(it.argument_span))
            }
            E::LiteralArray(it) => {
                ("LiteralArray", self.list(&it.expressions.iter().collect::<Vec<_>>()))
            }
            E::LiteralMap(it) => {
                let key = |key: &LiteralMapKey<'_>| match key {
                    LiteralMapKey::Property(LiteralMapPropertyKey { key, source_span, .. }) => {
                        format!("{key}{}", self.span(*source_span))
                    }
                    LiteralMapKey::Spread(it) => format!("...{}", self.span(it.source_span)),
                };
                let keys = it.keys.iter().map(key).collect::<Vec<_>>().join(" ");
                let values = self.list(&it.values.iter().collect::<Vec<_>>());
                ("LiteralMap", format!("{{{keys}}}{values}"))
            }
            E::ParenthesizedExpression(it) => {
                ("ParenthesizedExpression", self.list(&[&it.expression]))
            }
            E::TemplateLiteral(it) => ("TemplateLiteral", self.template_literal(it)),
            E::TaggedTemplateLiteral(it) => {
                let tag = self.expression(&it.tag);
                let span = self.span(it.template.source_span);
                let template = self.template_literal(&it.template);
                ("TaggedTemplateLiteral", format!("[{tag} TemplateLiteral{span}{template}]"))
            }
            E::ArrowFunction(it) => {
                let parameters = it.parameters.iter();
                let parameters =
                    parameters.map(|it| format!("{}{}", it.name, self.span(it.source_span)));
                let parameters = parameters.collect::<Vec<_>>().join(" ");
                ("ArrowFunction", format!("({parameters}){}", self.list(&[&it.body])))
            }
            other => panic!("no case has {other:?}"),
        };
        format!("{kind}{}{rest}", self.span(expression.source_span()))
    }
}

fn describe(template: &str) -> String {
    let allocator = Allocator::default();
    let template = allocator.alloc_str(template);
    let html = HtmlParser::new(&allocator, template, "test.html").parse();
    let transformer = HtmlToR3Transform::new(&allocator, template, TransformOptions::default());
    let nodes = transformer.transform(&html.nodes).nodes;
    let expression = match &nodes[0] {
        R3Node::BoundText(text) => &text.value,
        R3Node::Element(element) if element.inputs.is_empty() => &element.outputs[0].handler,
        R3Node::Element(element) => &element.inputs[0].value,
        R3Node::Template(node) => {
            let bound = node.template_attrs.iter().find_map(|attribute| match attribute {
                R3TemplateAttr::Bound(bound) => Some(&bound.value),
                R3TemplateAttr::Text(_) => None,
            });
            bound.unwrap()
        }
        node => panic!("no case has {node:?}"),
    };
    Printer { template }.expression(expression)
}

#[test]
fn has_the_spans_of_upstream() {
    let mut differences = String::new();
    for (template, expected) in CASES {
        let actual = describe(template);
        if actual != *expected {
            differences += &format!("{template}\n  expected {expected}\n  actual   {actual}\n");
        }
    }
    assert!(differences.is_empty(), "{differences}");
}
