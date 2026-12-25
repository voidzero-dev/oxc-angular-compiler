import type * as models from './models';
import { Directive, Input, InputSignal } from '@angular/core';

import { Entity, Kind, parse, Shape } from './models';

/** Type parameters that can be named elsewhere, by several ways. */
@Directive({ selector: '[appBounds]' })
export class Bounds<
  A,
  B extends Entity & { nested: Entity[] },
  C extends keyof B = keyof B,
> {
  @Input() a?: A;
  @Input() b?: B;
  @Input() c?: C;
}
@Directive({ selector: '[appGlobal]' })
export class Global<A, T extends Array<A> | HTMLElement = A[]> {
  @Input() appGlobal?: T;
}
@Directive({ selector: '[appSpace]' })
export class ViaNamespace<T extends models.Entity = models.Entity> {
  @Input() appSpace?: T;
}

interface Unexported {
  unexported: string;
}
/** Ones that cannot: a type that is not exported, one in a namespace, and other kinds of types. */
@Directive({ selector: '[appInlined]' })
export class Inlined<T extends Unexported> {
  @Input() appInlined?: T;
}
@Directive({ selector: '[appSpaced]' })
export class Spaced<T extends Shape.Box> {
  @Input() appSpaced?: T;
}
@Directive({ selector: '[appImported]' })
export class Imported<T extends import('./models').Entity> {
  @Input() appImported?: T;
}
@Directive({ selector: '[appQueried]' })
export class TypeQuery<T extends typeof parse> {
  @Input() appQueried?: T;
}
@Directive({ selector: '[appCalled]' })
export class Called<T extends (value: Kind) => InputSignal<string>> {
  @Input() appCalled?: T;
}
@Directive({ selector: '[appMapped]' })
export class Mapped<T extends { [K in Kind]: Entity }, U extends T extends object ? 1 : 2 = never> {
  @Input() appMapped?: T;
  @Input() other?: U;
}
