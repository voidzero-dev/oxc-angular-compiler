# Angular Conformance Test Results

## Summary

| Subsystem | Passed | Failed | Errors | Skipped | Total | Pass Rate |
|-----------|--------|--------|--------|---------|-------|-----------|
| ast_serializer | 6 | 0 | 0 | 0 | 6 | 100.0% |
| ast_spans | 55 | 0 | 0 | 0 | 55 | 100.0% |
| expression_lexer | 154 | 0 | 0 | 0 | 154 | 100.0% |
| expression_parser | 402 | 0 | 1 | 0 | 403 | 99.8% |
| expression_serializer | 44 | 0 | 0 | 0 | 44 | 100.0% |
| html_lexer | 297 | 0 | 0 | 0 | 297 | 100.0% |
| html_parser | 90 | 0 | 0 | 0 | 90 | 100.0% |
| html_whitespace | 21 | 0 | 0 | 0 | 21 | 100.0% |
| r3_transform | 184 | 0 | 0 | 0 | 184 | 100.0% |
| shadow_css | 187 | 0 | 0 | 0 | 187 | 100.0% |
| style_parser | 15 | 0 | 0 | 0 | 15 | 100.0% |
| **Total** | **1455** | **0** | **1** | **0** | **1456** | **99.9%** |

## Failed Tests

### expression_parser

#### should report error if interpolation is empty: CheckBinding { input: "`hello ${}`", expected: None }
Path: `parser/parseAction/template literals/should report error if interpolation is empty`

**Error:**
```
Unexpected parse errors: ["Parser Error: Unexpected token } at column 10 in [`hello ${}`]", "Parser Error: Template literal interpolation cannot be empty at column 10 in [`hello ${}`]"]
```

