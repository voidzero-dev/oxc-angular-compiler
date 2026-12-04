/**
 * Where open tag names, attribute names and unquoted attribute values end.
 *
 * As Angular's lexer (`isNameEnd`): whitespace, `>`, `<`, `/`, a quote and `=`
 * end each of them. So an `=` in an unquoted value ends it, and what follows
 * is an attribute with an empty name: `<a href=x?a=b>` has `href="x?a"` and
 * `""="b"`. A `/` ends an unquoted value too, so the real-world values below
 * have none.
 *
 * A quote after a name makes the tag incomplete, which is an error in both
 * compilers; ngtsc then emits no definition, so those shapes are checked in
 * `crates/oxc_angular_compiler/tests/html_parser_angular_errors_test.rs`.
 */
import type { Fixture } from '../types.js'

const MEMBERS = `
  name = 'n';
  y = 1;
  total = 2;
`

function fixture(name: string, description: string, template: string): Fixture {
  const className = `${name.replace(/(^|-)(\w)/g, (_, _dash, c) => c.toUpperCase())}Component`
  return {
    name,
    category: 'templates',
    description,
    className,
    type: 'full-transform',
    sourceCode: `
import { Component, CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';

@Component({
  selector: 'app-${name}',
  standalone: true,
  schemas: [CUSTOM_ELEMENTS_SCHEMA],
  template: \`${template}\`,
})
export class ${className} {${MEMBERS}}
    `.trim(),
    expectedFeatures: [],
  }
}

export const fixtures: Fixture[] = [
  fixture(
    'name-end-href-query',
    'An `=` in an unquoted href ends it: the rest is an attribute with an empty name',
    '<a href=x?a=b>link</a>',
  ),
  fixture(
    'name-end-value-equals',
    'An unquoted value with two `=`',
    '<div a=b=c></div><span title=a=b=c>t</span>',
  ),
  fixture('name-end-tag-equals', 'An `=` right after the tag name', '<a=b>x</a>'),
  fixture('name-end-empty-value', 'An empty unquoted value before `=`', '<div a= =b></div>'),
  fixture(
    'name-end-binding-equals',
    'A property binding whose unquoted value has an `=`',
    '<div [title]=y=z></div><span [attr.data-x]=y=z></span>',
  ),
  fixture(
    'name-end-real-world-unquoted',
    'Real-world unquoted attributes, some with `=` in them',
    `<nav class=main-nav>
  <a href=search?q=angular&amp;page=2 target=_blank>Search</a>
  <a href=page.html?a=1&b=2 rel=noopener>Page</a>
  <a href=#top?x=1 class=link>Top</a>
  <img src=logo.png alt=Logo width=100 height=40>
</nav>
<table><tr><td colspan=2 class=total>Total: {{ total }}</td></tr></table>
<input type=text value={{name}} placeholder=Name>
<button type=submit disabled>Go</button>`,
  ),
]
