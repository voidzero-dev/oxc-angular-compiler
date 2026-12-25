import { AsyncPipe, CommonModule, NgFor, NgIf } from '@angular/common';
import * as ng from '@angular/core';
import { Component, CUSTOM_ELEMENTS_SCHEMA, Directive, forwardRef } from '@angular/core';
import { pipes, Badge, Tooltip, WidgetsModule } from 'lib';

import * as values from './values';
import { ALL, COMMON, EXPORT_AS, group, SELECTOR } from './values';
import { Button, CARD_PARTS, Chip, Panel, text } from './widgets';
import type { Ripple } from './widgets';

/** Classes of packages, by name. */
@Component({
  selector: 'app-names',
  imports: [NgIf, NgFor, AsyncPipe],
  template: `<p *ngIf="open">{{ later | async }}</p>
    <p *ngFor="let name of names">{{ name.length }}</p>`,
})
export class Names1 {
  open = true;
  later = Promise.resolve(1);
  names = ['a'];
}

/** Whole NgModules, one of them known under another name. */
@Component({
  selector: 'app-modules',
  imports: [CommonModule, WidgetsModule],
  template: `<i *ngIf="count > 1" [libTooltip]="'text'">{{ count | plural: 'one' : 'many' }}</i>
    <lib-badge [count]="count" tooltip="t" /><lib-tree-node [treeNode]="1" />`,
})
export class Modules {
  count = 2;
}

/** Through barrels, aliases, a default export, an exported namespace and a namespace import. */
@Component({
  selector: 'app-barrels',
  imports: [Button, Panel, Chip, text.Shout, text.Paragraph, pipes.PluralPipe, values.COMMON],
  template: `<app-button (pressed)="press($event)" /><app-card /><app-chip />
    <p>{{ 'a' | shout }} {{ 2 | plural: 'one' : 'many' }} {{ 0 | date }}</p>`,
})
export class Barrels {
  press(event: MouseEvent) {}
}

/** Lists that are computed, here and in other files. */
const OWN = [Badge, Tooltip];
@Component({
  selector: SELECTOR,
  exportAs: EXPORT_AS.value,
  imports: [
    OWN,
    ...CARD_PARTS,
    ...ALL,
    values.GROUPS.actions,
    values.GROUPS['text'].pipes,
    group(Chip),
    forwardRef(() => Later),
    [[COMMON]],
  ],
  schemas: [CUSTOM_ELEMENTS_SCHEMA],
  template: `<app-later /><my-element [any]="1" /><lib-badge [count]="1" />
    <span cardTitle appRipple #r="ripple"></span>`,
})
export class Computed {}

@Component({ selector: 'app-later', template: '' })
export class Later {}

/** Imports that are only for some `@defer` blocks. */
@Component({
  selector: 'app-deferred',
  imports: [Later],
  deferredImports: { first: [Button, text.Shout], second: [Button, [Chip]] },
  template: `@defer (name first) { <app-button />{{ 'a' | shout }} } @defer (name second) { <app-chip /> } <app-later />`,
})
export class Deferred {}

/** Decorators through a namespace, a class without a selector, and one that nothing exports. */
@ng.Component({ template: '<app-hidden [value]="1" />', imports: [ng.forwardRef(() => Hidden)] })
export class NoSelector {}

@Directive({ selector: 'app-hidden', inputs: ['value'] })
class Hidden {
  value = 0;
}

/** A class in a function, and one whose name is used twice. */
export function make() {
  @Component({ selector: 'app-local', imports: [Later], template: '<app-later />' })
  class Later2 {}
  return Later2;
}
export namespace nested {
  @Component({ selector: 'app-nested', template: '{{ value }}', preserveWhitespaces: true })
  export class Later {
    value = 1;
  }
}
export type { Ripple };
