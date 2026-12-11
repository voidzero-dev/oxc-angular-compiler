/**
 * `[attr.x]`, `[class.x]` and `[style.x]` bindings on a plain `<ng-template>`.
 *
 * Angular turns them into property bindings (`ɵɵproperty`, `ɵɵariaProperty`,
 * `ɵɵdomProperty`) listed in the template's consts after the bindings marker.
 * On a structural template the attribute binding stays on the inner element.
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    name: 'ng-template-attr-binding',
    category: 'bindings',
    description: 'Attribute, class and style bindings on ng-template become properties',
    className: 'NgTemplateAttrBindingComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';
import { NgIf } from '@angular/common';

@Component({
  selector: 'app-ng-template-attr-binding',
  standalone: true,
  imports: [NgIf],
  template: \`
    <ng-template [attr.aria-label]="label"></ng-template>
    <ng-template attr.title="s" [attr.x]="x" [foo]="foo"></ng-template>
    <ng-template attr.x="a{{ x }}" [attr.xlink:href]="url"></ng-template>
    <ng-template [class.a]="on" [style.width]="w" [style.height.px]="h"></ng-template>
    <ng-template [attr.class]="cls" [attr.innerHTML]="html"></ng-template>
    <ng-template [attr.title]="label" i18n-attr.title></ng-template>
    <ng-template attr.title="a{{ label }}" i18n-attr.title></ng-template>
    <div *ngIf="on" [attr.x]="x"></div>
  \`,
})
export class NgTemplateAttrBindingComponent {
  label = 'label';
  x = 'x';
  foo = 'foo';
  url = '#icon';
  on = true;
  w = '10px';
  h = 10;
  cls = 'c';
  html = '<b>x</b>';
}
    `.trim(),
    expectedFeatures: ['ɵɵtemplate', 'ɵɵproperty', 'ɵɵariaProperty', 'ɵɵi18nAttributes'],
  },
  {
    name: 'ng-template-attr-binding-dom-only',
    category: 'bindings',
    description: 'Attribute bindings on ng-template in a DOM-only template',
    className: 'NgTemplateAttrBindingDomOnlyComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-ng-template-attr-binding-dom-only',
  standalone: true,
  template: \`
    <ng-template [attr.aria-label]="label"></ng-template>
    <ng-template attr.title="s" [attr.x]="x" [foo]="foo"></ng-template>
    <ng-template [class.a]="on" [style.width]="w"></ng-template>
  \`,
})
export class NgTemplateAttrBindingDomOnlyComponent {
  label = 'label';
  x = 'x';
  foo = 'foo';
  on = true;
  w = '10px';
}
    `.trim(),
    expectedFeatures: ['ɵɵdomTemplate', 'ɵɵdomProperty', 'ɵɵattribute'],
  },
]
