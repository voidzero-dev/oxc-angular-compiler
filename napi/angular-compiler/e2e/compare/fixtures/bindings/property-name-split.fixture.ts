/**
 * How `style.` / `class.` / `attr.` binding names are split (Angular 22.3).
 *
 * Templates take `parts[1]` as the style name and only `parts[2]` as the unit,
 * also for two-way bindings. Host bindings strip `!important` and take the
 * unit after the last `.`.
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    name: 'template-property-name-split',
    category: 'bindings',
    description: 'Two-way style/class/attr bindings, style units and dotted class names',
    className: 'TemplatePropertyNameSplitComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-template-property-name-split',
  standalone: true,
  template: \`
    <div [(style.--x)]="w" bindon-style.width="w" bindon-attr.title="t" [(class.a.b)]="on"></div>
    <div [style.width.px.em]="w" [style.--a.b.c]="w" [class.px-3.5]="on"></div>
    <div [style.height!important]="w" [class.c!important]="on"></div>
  \`,
})
export class TemplatePropertyNameSplitComponent {
  w = 1;
  t = 'title';
  on = true;
}
    `.trim(),
    expectedFeatures: ['ɵɵstyleProp', 'ɵɵclassProp', 'ɵɵattribute', 'ɵɵtwoWayListener'],
  },
  {
    name: 'host-property-name-split',
    category: 'bindings',
    description: 'Host style units after the last dot and !important',
    className: 'HostPropertyNameSplitDirective',
    type: 'full-transform',
    sourceCode: `
import { Directive, HostBinding } from '@angular/core';

@Directive({
  selector: '[appHostPropertyNameSplit]',
  standalone: true,
  host: {
    '[style.--a.b.c]': 'v',
    '[style.width.px.em]': 'v',
    '[style.--u.px!important]': 'v',
    '[class.a.b!important]': 'on',
  },
})
export class HostPropertyNameSplitDirective {
  v = 1;
  on = true;
  @HostBinding('style.--k!important') k = 2;
}
    `.trim(),
    expectedFeatures: ['ɵɵstyleProp', 'ɵɵclassProp'],
  },
]
