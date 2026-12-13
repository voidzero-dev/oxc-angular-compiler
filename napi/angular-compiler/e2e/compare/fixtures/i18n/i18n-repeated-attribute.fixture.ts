/**
 * Repeated attributes with one i18n marker: each attribute with a value has its
 * own message, and a property binding reads the message of the last plain
 * attribute with its name (Angular 22.3).
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    name: 'i18n-repeated-attribute',
    category: 'i18n',
    description: 'Repeated i18n attributes get one message each',
    className: 'I18nRepeatedAttributeComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-i18n-repeated-attribute',
  standalone: true,
  template: \`
      <span i18n-title="m|d" title="t" title="u"></span>
      <div ngNonBindable><span i18n-title title="a" title="b"></span></div>
      <ng-template i18n-title title="c" title="d"></ng-template>
      <span i18n-title title="e" [title]="x"></span>
      <span i18n-title title="f {{ x }}" title="g {{ y }}"></span>
    \`,
})
export class I18nRepeatedAttributeComponent {
  x = 1;
  y = 2;
}
    `.trim(),
    expectedFeatures: ['ɵɵi18nAttributes', 'ɵɵi18nExp'],
  },
]
