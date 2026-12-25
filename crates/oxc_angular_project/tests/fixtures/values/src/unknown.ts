import { Component, Directive, Input } from '@angular/core';

import { HOST, hostOf, LISTENER, LOADED, OPTIONS, role } from './unknown_values';

/**
 * A value that nobody knows, where ngtsc does without one: the class has everything else, and the
 * templates that use it are checked.
 */
@Directive({ selector: '[known-1]', inputs: [{ name: 'one', alias: LOADED }] })
export class Alias {
  one = 1;
}
@Directive({ selector: '[known-2]', inputs: [{ name: 'one', alias: OPTIONS.alias }] })
export class AliasOfObject {
  one = 1;
}
@Directive({ selector: '[known-3]', inputs: [{ name: 'one', required: OPTIONS.required }] })
export class Required {
  one = 1;
}
@Directive({ selector: '[known-4]' })
export class Decorators {
  @Input({ alias: LOADED }) one = 1;
  @Input(OPTIONS) two = 1;
  @Input({ required: OPTIONS.required, alias: 'other' }) three = 1;
}
@Directive({ selector: '[known-5]', host: HOST })
export class Host {
  name = '';
}
@Directive({ selector: '[known-6]', host: { ...HOST, title: 'a' } })
export class SpreadHost {
  name = '';
}
@Directive({ selector: '[known-7]', host: hostOf('a') })
export class CalledHost {}
@Directive({ selector: '[known-8]', host: role() })
export class ReturnedHost {}
@Component({ selector: 'known-9', template: '{{ one }}', host: { role: LOADED } })
export class ConstantHost {
  one = 1;
}
@Directive({ selector: '[known-10]', host: { ['role']: OPTIONS.alias } })
export class PropertyHost {}

/** A binding needs its text. */
@Directive({ selector: '[wrong-1]', host: LISTENER })
export class Listener {}

/** Both sides have to be known, also if the first one is the value. */
@Directive({ selector: '[wrong-2]', outputs: ['one'] || [LOADED] })
export class KnownList {
  @Input() one = 1;
}
@Directive({ selector: '[wrong-3]', outputs: ['one'] || LOADED })
export class UnknownOutputs {}
@Directive({ selector: '[wrong-4]', outputs: ['one'] || `${LOADED}` })
export class ComputedOutputs {}
@Component({ selector: 'wrong-5', template: '', styles: ['p {}'] || (LOADED as any) })
export class UnknownStyles {}

@Component({
  selector: 'known-uses',
  template: `
    <i known-1 [one]="1"></i><i known-2 [one]="1"></i><i known-3 [one]="1"></i>
    <i known-4 [one]="1" [two]="1" [other]="1"></i>
    <i known-5></i><i known-6></i><i known-7></i><i known-8></i><known-9 /><i known-10></i>
  `,
  imports: [
    Alias,
    AliasOfObject,
    Required,
    Decorators,
    Host,
    SpreadHost,
    CalledHost,
    ReturnedHost,
    ConstantHost,
    PropertyHost,
  ],
})
export class Uses {}
