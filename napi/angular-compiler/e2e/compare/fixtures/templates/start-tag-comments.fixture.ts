/**
 * Comments between the attributes of a start tag (Angular 22), and `<!x>`.
 *
 * As Angular's lexer, `//` in a start tag starts a comment up to the end of
 * the line, and `/*` one up to `*\/`. The parser keeps them on the element
 * (`StartTagComment`), and they never reach the compiled output: the
 * attributes and bindings around them compile as if they were not there.
 * A `<!` that starts no comment or CDATA section is a DOCTYPE, which the
 * parser skips.
 *
 * An unclosed `//` or `/*` takes the rest of the template, leaving the tag
 * incomplete, which is an error in both compilers; those shapes are checked in
 * `crates/oxc_angular_compiler/tests/html_lexer_test.rs`.
 */
import type { Fixture } from '../types.js'

const MEMBERS = `
  name = 'n';
  items = [1, 2];
  show = true;
  count = 2;
  onClick(_e: unknown) {}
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
import { NgIf } from '@angular/common';

@Component({
  selector: 'app-${name}',
  standalone: true,
  imports: [NgIf],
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
    'start-tag-comment-single-line',
    'A `//` comment up to the end of the line, between attributes',
    `<div class="a" // the class
     title="t">x</div>
<span // first
      // second
      id="s">y</span>`,
  ),
  fixture(
    'start-tag-comment-multi-line',
    'A `/* */` comment, on one line and over several, between attributes',
    `<div /* before */ class="a" /* between */ title="t" /* after */>x</div>
<p /*
  over
  lines
*/ id="p">y</p>
<b/**/class=c>z</b>`,
  ),
  fixture(
    'start-tag-comment-bindings',
    'Comments around property, event, two-way and attribute bindings',
    `<input /* value */ [value]="name" // when it changes
       (input)="onClick($event)" /* attr */ [attr.aria-label]="name" // done
       >
<button (click)="onClick($event)" /* class */ [class.on]="show" [style.width.px]="count">go</button>
<my-cmp [(value)]="name" // banana
></my-cmp>`,
  ),
  fixture(
    'start-tag-comment-void-tags',
    'Comments in void and self-closing tags',
    `<br /* a break */>
<img src="a.png" // the image
     alt="a"/>
<input type="text" /* self closed */ />
<hr// rule
/>
<my-cmp /* custom */ a="b" />`,
  ),
  fixture(
    'start-tag-comment-structural',
    'Comments next to a structural directive, a reference and on ng-template / ng-container / ng-content',
    `<div *ngIf="show" /* if */ #ref // the ref
     class="c">{{ ref.className }}</div>
<ng-template /* t */ [ngIf]="show"><i>t</i></ng-template>
<ng-container // c
 *ngIf="show">c</ng-container>
<ng-content /* p */ select="b"></ng-content>
@for (item of items; track item) {
  <li /* item */ [title]="item">{{ item }}</li>
}`,
  ),
  fixture(
    'start-tag-comment-i18n',
    'Comments on translated elements and attributes',
    `<div i18n /* text */ title="Hello" i18n-title // attr
 >Hello {{ name }} <b /* bold */>there</b></div>`,
  ),
  fixture(
    'start-tag-comment-like-text',
    'Slashes that start no comment: in quoted and unquoted values, in text, and a `/ ` before `>`',
    `<a href="//example.com/a/*b*/">link</a>
<a href=x title="/* no */">x</a>
<p>a // b /* c */ d</p>
<div [title]="'//' + name">{{ name + '/*' }}</div>`,
  ),
  fixture(
    'bang-doctype',
    'A DOCTYPE, and any `<!` that starts no comment, which the parser skips',
    `<!DOCTYPE html><!b>a<!x y z>b<!>c<!-- comment -->d`,
  ),
]
