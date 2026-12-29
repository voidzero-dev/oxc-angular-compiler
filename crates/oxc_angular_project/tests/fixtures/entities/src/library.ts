import { Directive, Input } from '@angular/core';

export class Names {
  static first = 'app-first';
  static list = ['a'];
  static make() {
    return 'app-made';
  }
}
export const object = { text: 'app-text', deep: { text: 'app-deep' }, Names };
export enum Kind {
  One = 'app-one',
  Two = 'app-two',
}
export const text = 'app-variable';
export function make(name: string) {
  return 'app-' + name;
}
export namespace Space {
  export const text = 'app-space';
  export const object = { text: 'app-in-space' };
  export enum Kind {
    One = 'app-kind',
  }
  export class Inner {
    static first = 'app-in-class';
    static make() {
      return 'app-in-space';
    }
  }
}
export import InnerAgain = Space.Inner;

@Directive({ selector: '[known]' })
export class Known {
  @Input() known = 1;
}
