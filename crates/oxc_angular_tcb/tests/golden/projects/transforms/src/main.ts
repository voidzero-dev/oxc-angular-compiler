import { Component, Directive, Input } from '@angular/core';
import { toLength, toScale } from 'units';

import { toKind, toPoint } from './convert';
import { Items, Places, Units } from './directives';
import { Point } from './point';

/** In the file of the component. */
@Directive({ selector: '[appOwn]' })
class Own {
  @Input({ transform: toLength }) length = 0;
  @Input({ transform: toScale }) scale = 1;
  @Input({ transform: toKind }) kind = 'a';
  @Input({ transform: toPoint }) point = 0;
}

const TEMPLATE_DIRECTIVES = [Units, Items, Places, Own];

@Component({
  selector: 'app-main',
  imports: [TEMPLATE_DIRECTIVES],
  template: `
    <p appUnits [length]="length" [lengths]="[1, '2']" [scale]="'small'" [size]="{ width: 1 }" [unit]="{ name: 'px' }"></p>
    <p [appItems]="[1, 2]" [length]="length" [scale]="'large'" [size]="ratio"></p>
    <p [appItems]="items" [length]="1"></p>
    <p appPlace [kind]="'a'" [point]="point" [extent]="1" [place]="point"></p>
    <p appOwn [length]="length" [scale]="'large'" [kind]="'b'" [point]="{ kind: 'a' }"></p>
  `,
})
export class Main {
  length = '1px';
  items = ['a'];
  ratio = { value: 1 };
  point = new Point(1);
}
