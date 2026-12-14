/**
 * An attribute interpolation written with HTML entities: Angular finds it in the
 * decoded value, so `title="&#123;&#123;x&#125;&#125;"` binds `title`.
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    name: 'entity-encoded-attribute-interpolation',
    category: 'bindings',
    description:
      'Encoded {{ }} in attribute values, fully and partly encoded, mixed with a plain one',
    className: 'EntityEncodedInterpolationComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-entity-encoded-interpolation',
  standalone: true,
  template: \`
    <div title="&#123;&#123;x&#125;&#125;"></div>
    <div title="&#123;{x}&#125;"></div>
    <div title="&lbrace;&lbrace;x&rbrace;&rbrace;"></div>
    <div title="a &amp; &#123;&#123;x&#125;&#125; b {{y}}"></div>
    <div attr.aria-label="&#123;&#123;y&#125;&#125;"></div>
    <ng-template title="&#123;&#123;x&#125;&#125;"></ng-template>
  \`,
})
export class EntityEncodedInterpolationComponent {
  x = 1;
  y = 2;
}
    `.trim(),
    expectedFeatures: ['ɵɵinterpolate', 'ɵɵinterpolate2', 'ɵɵattribute'],
  },
]
