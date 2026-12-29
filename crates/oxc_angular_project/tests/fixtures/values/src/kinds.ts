import { ChangeDetectionStrategy, Directive, forwardRef, NO_ERRORS_SCHEMA } from '@angular/core';

import { One } from './classes';
import * as functions from './functions';
import { held, list, same, toText } from './functions';
import { Kind, names } from './index';

/**
 * Each kind of value, as it is after a function of another file has had it. A selector can be
 * none of them, and the error says what it is.
 */
@Directive({ selector: same(null) })
export class Null {}
@Directive({ selector: same(undefined) })
export class Undefined {}
@Directive({ selector: same(true) })
export class Boolean {}
@Directive({ selector: same(-1.5) })
export class Number {}
@Directive({ selector: same([1, [names], 'a']) })
export class List {}
@Directive({ selector: same({ a: 1, 'b-c': [One], ...names }) })
export class Object {}
@Directive({ selector: same(Kind.First) })
export class EnumMember {}
@Directive({ selector: same(ChangeDetectionStrategy.OnPush) })
export class CoreEnumMember {}
@Directive({ selector: same(Kind) })
export class Enum {}
@Directive({ selector: same(One) })
export class Class {}
@Directive({ selector: same(toText) })
export class Function {}
@Directive({ selector: same(functions) })
export class Module {}
@Directive({ selector: same(functions.Names.of) })
export class StaticMethod {}
@Directive({ selector: same(NO_ERRORS_SCHEMA) })
export class CoreConstant {}
@Directive({ selector: same(forwardRef(() => One)) })
export class ForwardRef {}
@Directive({ selector: same([].concat) })
export class KnownFunction {}
@Directive({ selector: same(() => 1) })
export class Arrow {}
@Directive({ selector: same(document) as any })
export class Global {}
@Directive({ selector: held([1, unknown(), One]).value })
export class DynamicInList {}

/** In a list these can be told from each other as well. */
@Directive({
  selector: list<unknown>(null, undefined, false, 0, '', [], {}, Kind.Row, One, functions, unknown()) as any,
})
export class All {}

declare const document: any;
declare function unknown(): any;
