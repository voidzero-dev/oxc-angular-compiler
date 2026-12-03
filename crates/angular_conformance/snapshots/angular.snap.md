# Angular Conformance Test Results

## Summary

| Subsystem | Passed | Failed | Errors | Skipped | Total | Pass Rate |
|-----------|--------|--------|--------|---------|-------|-----------|
| ast_serializer | 6 | 0 | 0 | 0 | 6 | 100.0% |
| ast_spans | 55 | 0 | 0 | 0 | 55 | 100.0% |
| expression_lexer | 154 | 0 | 0 | 0 | 154 | 100.0% |
| expression_parser | 401 | 1 | 1 | 0 | 403 | 99.5% |
| expression_serializer | 44 | 0 | 0 | 0 | 44 | 100.0% |
| html_lexer | 297 | 0 | 0 | 0 | 297 | 100.0% |
| html_parser | 90 | 0 | 0 | 0 | 90 | 100.0% |
| html_whitespace | 21 | 0 | 0 | 0 | 21 | 100.0% |
| r3_transform | 180 | 4 | 0 | 0 | 184 | 97.8% |
| shadow_css | 185 | 2 | 0 | 0 | 187 | 98.9% |
| style_parser | 15 | 0 | 0 | 0 | 15 | 100.0% |
| **Total** | **1448** | **7** | **1** | **0** | **1456** | **99.5%** |

## Failed Tests

### expression_parser

#### should report error if interpolation is empty: CheckBinding { input: "`hello ${}`", expected: None }
Path: `parser/parseAction/template literals/should report error if interpolation is empty`

**Error:**
```
Unexpected parse errors: ["Unexpected token } at column 10 in [`hello ${}`]", "Template literal interpolation cannot be empty at column 10 in [`hello ${}`]"]
```

#### should report an error if a template literal with an interpolation is not closed: ExpectBindingError { input: "`hello ${a}", error_contains: "Unterminated template literal" }
Path: `parser/parseAction/template literals/should report an error if a template literal with an interpolation is not closed`

**Expected:**
```
Error containing: Unterminated template literal
```

**Actual:**
```
No errors
```

### r3_transform

#### should ignore <script> elements inherited into custom namespaces: ExpectFromHtml { input: "<xhtml:div xmlns:xhtml=\"http://www.w3.org/1999/xhtml\"><script [textContent]=\"evil\"></script><span>safe</span></xhtml:div>", expected: [Array [String("Element"), String(":xhtml:div")], Array [String("TextAttribute"), String(":xmlns:xhtml"), String("http://www.w3.org/1999/xhtml")], Array [String("Element"), String(":xhtml:span")], Array [String("Text"), String("safe")]], ignore_error: false }
Path: `R3 template transform/<script> and <style> elements/should ignore <script> elements inherited into custom namespaces`

**Expected:**
```
[Element, :xhtml:div]
[TextAttribute, :xmlns:xhtml, http://www.w3.org/1999/xhtml]
[Element, :xhtml:span]
[Text, safe]
```

**Actual:**
```
[Element, :xhtml:div]
[TextAttribute, :xmlns:xhtml, http://www.w3.org/1999/xhtml]
[Element, :xhtml:script]
[BoundAttribute, 0, textContent, evil]
[Element, :xhtml:span]
[Text, safe]
```

**Diff:**
```diff
 [Element, :xhtml:div]
 [TextAttribute, :xmlns:xhtml, http://www.w3.org/1999/xhtml]
+[Element, :xhtml:script]
+[BoundAttribute, 0, textContent, evil]
 [Element, :xhtml:span]
 [Text, safe]

```

#### should ignore custom-namespaced <script> elements inside of elements with ngNonBindable: ExpectFromHtml { input: "<foo:div ngNonBindable><script>evil</script><span>safe</span></foo:div>", expected: [Array [String("Element"), String(":foo:div")], Array [String("TextAttribute"), String("ngNonBindable"), String("")], Array [String("Element"), String(":foo:span")], Array [String("Text"), String("safe")]], ignore_error: false }
Path: `R3 template transform/ngNonBindable/should ignore custom-namespaced <script> elements inside of elements with ngNonBindable`

**Expected:**
```
[Element, :foo:div]
[TextAttribute, ngNonBindable, ]
[Element, :foo:span]
[Text, safe]
```

**Actual:**
```
[Element, :foo:div]
[TextAttribute, ngNonBindable, ]
[Element, :foo:script]
[Text, evil]
[Element, :foo:span]
[Text, safe]
```

**Diff:**
```diff
 [Element, :foo:div]
 [TextAttribute, ngNonBindable, ]
+[Element, :foo:script]
+[Text, evil]
 [Element, :foo:span]
 [Text, safe]

```

#### should parse a valid @content block: ExpectFromHtml { input: "\n        @content(icon) {\n          <span>Icon content</span>\n        }\n      ", expected: [Array [String("ContentBlock"), String("icon")], Array [String("Element"), String("span")], Array [String("Text"), String("Icon content")]], ignore_error: false }
Path: `R3 template transform/@content blocks/should parse a valid @content block`

**Expected:**
```
[ContentBlock, icon]
[Element, span]
[Text, Icon content]
```

**Actual:**
```

```

**Diff:**
```diff
-[ContentBlock, icon]
-[Element, span]
-[Text, Icon content]

```

#### should parse a valid @content block with variables: ExpectFromHtml { input: "\n        @content(icon; let a, b) {\n          <span>Icon content</span>\n        }\n      ", expected: [Array [String("ContentBlock"), String("icon")], Array [String("Variable"), String("a"), String("")], Array [String("Variable"), String("b"), String("")], Array [String("Element"), String("span")], Array [String("Text"), String("Icon content")]], ignore_error: false }
Path: `R3 template transform/@content blocks/should parse a valid @content block with variables`

**Expected:**
```
[ContentBlock, icon]
[Variable, a, ]
[Variable, b, ]
[Element, span]
[Text, Icon content]
```

**Actual:**
```

```

**Diff:**
```diff
-[ContentBlock, icon]
-[Variable, a, ]
-[Variable, b, ]
-[Element, span]
-[Text, Icon content]

```

### shadow_css

#### should disable encapsulation of nested selectors if the parent selector ends with ::ng-deep: ShimCss { input: ".foo { .bar ::ng-deep { .baz { color: red; } } }", content_attr: "contenta", host_attr: None, expected: ".foo[contenta] { .bar[contenta] { .baz { color: red; } } }", normalized: true }
Path: `ShadowCss nesting/should disable encapsulation of nested selectors if the parent selector ends with ::ng-deep`

**Expected:**
```
.foo[contenta] { .bar[contenta] { .baz { color: red; } } }
```

**Actual:**
```
.foo[contenta] { .bar ::ng-deep { .baz { color: red; } } }
```

**Diff:**
```diff
Normalized comparison: expected='.foo[contenta]{ .bar[contenta]{ .baz{ color:red;}}}', actual='.foo[contenta]{ .bar ::ng-deep{ .baz{ color:red;}}}'
```

#### should disable encapsulation of nested selectors if the parent selector starts with ::ng-deep: ShimCss { input: ".foo { ::ng-deep .bar { .baz { color: red; } } }", content_attr: "contenta", host_attr: None, expected: ".foo[contenta] { .bar { .baz { color: red; } } }", normalized: true }
Path: `ShadowCss nesting/should disable encapsulation of nested selectors if the parent selector starts with ::ng-deep`

**Expected:**
```
.foo[contenta] { .bar { .baz { color: red; } } }
```

**Actual:**
```
.foo[contenta] { ::ng-deep .bar { .baz { color: red; } } }
```

**Diff:**
```diff
Normalized comparison: expected='.foo[contenta]{ .bar{ .baz{ color:red;}}}', actual='.foo[contenta]{ ::ng-deep .bar{ .baz{ color:red;}}}'
```

