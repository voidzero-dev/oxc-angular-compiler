import { Component } from '@angular/core';

import { Items, Places, Units } from './directives';

/** Its block is in the check file. */
@Component({
  selector: 'app-other',
  imports: [Units, Items, Places],
  template: `
    <p appUnits [length]="1" [scale]="'small'" [size]="{ width: 1 }" [unit]="{ name: 'px' }"></p>
    <p [appItems]="[1, 2]" length="1" [size]="{ value: 1 }"></p>
    <p appPlace [kind]="'a'" [point]="{ kind: 'b' }" [extent]="{ kind: 'a' }" [place]="{ x: 1 }"></p>
  `,
})
export class Other {}
