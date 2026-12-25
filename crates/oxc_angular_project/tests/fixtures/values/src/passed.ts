import { Component, Directive, Input } from '@angular/core';

import {
  again,
  CALLED,
  CALLED_NAMED,
  CALLED_OTHER,
  inOther,
  named,
  optionsOf,
  withDefault,
} from './passed_values';

/** A function expression as an argument: `{ transform }` is the expression itself. */
@Directive({ selector: '[passed-1]' })
export class Passed {
  @Input(optionsOf((value: string) => value.length)) one = 0;
  @Input(optionsOf(function (value: string) { return value.length; })) two = 0;
  @Input(withDefault()) three = 0;
  @Input(inOther({ transform: (value: string) => value.length })) four = 0;
  @Input({ ...optionsOf((value: string) => value.length), alias: 'five' }) fifth = 0;
  @Input(CALLED) six = 0;
  @Input(CALLED_OTHER) seven = 0;
}

/** A name is not. */
@Directive({ selector: '[passed-2]' })
export class ByName {
  @Input(named((value: string) => value.length)) one = 0;
}
@Directive({ selector: '[passed-3]' })
export class ByNameOfConstant {
  @Input(CALLED_NAMED) one = 0;
}
@Directive({ selector: '[passed-4]' })
export class ByNameOfFunction {
  @Input(again((value: string) => value.length)) one = 0;
}
@Directive({ selector: '[passed-5]' })
export class Untyped {
  @Input(optionsOf((value) => value)) one = 0;
}

@Component({
  selector: 'passed-uses',
  template: `<i passed-1 [one]="'a'" [two]="'a'" [three]="'a'" [other]="'a'" [five]="'a'" [six]="'a'"
    [seven]="'a'"></i>`,
  imports: [Passed],
})
export class UsesPassed {}
