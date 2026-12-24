import { Directive, Input } from '@angular/core';
import { toLength, toLengths, toScale, toSize, toUnit, type Length as Extent } from 'units';

import { toKind, toPoint, type Options } from './convert';
import { Point as Place } from './point';

@Directive({ selector: '[appUnits]' })
export class Units {
  @Input({ transform: toLength }) length = 0;
  @Input({ transform: toLengths }) lengths: number[] = [];
  @Input({ transform: toScale }) scale = 1;
  @Input({ transform: toSize }) size = 1;
  @Input({ transform: toUnit }) unit = '';
}

/** With a type constructor. */
@Directive({ selector: '[appItems]' })
export class Items<T> {
  @Input() appItems: T[] = [];
  @Input({ transform: toLength }) length = 0;
  @Input({ transform: toScale }) scale = 1;
  @Input({ transform: toSize }) size = 1;
}

@Directive({ selector: '[appPlace]' })
export class Places {
  @Input({ transform: toKind }) kind = 'a';
  @Input({ transform: toPoint }) point = 0;
  @Input({ transform: (value: Extent | Options) => String(value) }) extent = '';
  @Input({ transform: (value: Place) => value.x }) place = 0;
}
