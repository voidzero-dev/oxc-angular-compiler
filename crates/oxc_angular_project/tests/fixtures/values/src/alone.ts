import {
  Component,
  ContentChildren,
  Directive,
  HostBinding,
  HostListener,
  Input,
  Output,
  Pipe,
  ViewChild,
  ViewChildren,
} from '@angular/core';

import { One } from './classes';
import * as functions from './functions';
import { list, same } from './functions';
import { Kind, MAIN, names, REST } from './index';

/** A field for each class, and nothing else that makes the class wait for the other files. */
const index: any = Kind.Second;

@Directive({ selector: 'a' })
export class NamedPredicate {
  @ViewChild(Kind.Second as any) a: unknown;
}
@Directive({ selector: 'a' })
export class ComputedPredicate {
  @ViewChildren(same(1)) a: unknown;
}
@Directive({ selector: 'a' })
export class LengthPredicate {
  @ViewChild(names.deep.length as any) a: unknown;
}
@Directive({ selector: 'a' })
export class LocalPredicate {
  @ContentChildren(index) a: unknown;
}
@Directive({ selector: 'a' })
export class ObjectPredicate {
  @ViewChild(names as any) a: unknown;
}
@Directive({ selector: 'a' })
export class ModulePredicate {
  @ViewChild(functions as any) a: unknown;
}
@Directive({ selector: 'a' })
export class ListPredicate {
  @ViewChild(names.deep as any) a: unknown;
}
@Directive({ selector: 'a' })
export class SetPredicate {
  @ViewChild(REST[0]) set a(_: unknown) {}
  @ViewChild(names['b' as 'main'] as any) b() {}
  @ViewChild(Kind as any) accessor c: unknown;
}
@Directive({ selector: 'a', queries: { a: new ViewChild(index) } })
export class ListedPredicate {
  a: unknown;
}
@Directive({ selector: 'a', queries: { a: new ContentChildren(names.deep as any) } })
export class ListedListPredicate {
  a: unknown;
}
@Directive({ selector: 'a' })
export class RightPredicates {
  @ViewChild(One) a: unknown;
  @ViewChild(MAIN) b: unknown;
  @ViewChild(list('a', MAIN) as any) c: unknown;
  @ViewChild(same(One)) d: unknown;
  @ViewChild(unknown()) e: unknown;
}

@Directive({ selector: 'a', host: { a: Kind.Second as any } })
export class HostMember {}
@Directive({ selector: 'a', host: { a: same(1) } })
export class HostCall {}
@Directive({ selector: 'a', host: { '[a]': names.deep.length as any } })
export class HostLength {}
@Directive({ selector: 'a', host: { a: same(MAIN), '(b)': same(MAIN) } })
export class HostText {}

@Directive({ selector: 'a' })
export class InputAlias {
  @Input({ alias: same(1) }) a: unknown;
}
@Directive({ selector: 'a' })
export class OutputAlias {
  @Output(same(1)) a: unknown;
}
@Directive({ selector: 'a' })
export class BoundName {
  @HostBinding(same(1)) a: unknown;
}
@Directive({ selector: 'a' })
export class EventName {
  @HostListener(same(1)) a() {}
}
@Directive({ selector: 'a' })
export class EventArguments {
  @HostListener('a', [names.deep.length as any]) a() {}
}
@Directive({ selector: 'a' })
export class QueryOption {
  @ViewChild('a', { static: same(1) }) a: unknown;
}
@Pipe({ name: 'a', pure: same(1) })
export class Pure {
  transform() {}
}
@Component({ template: '', styles: same(1) })
export class Styles {}
@Component({ template: '', preserveWhitespaces: same(1) })
export class PreserveWhitespaces {}

/** The error of a block is at what is assigned to it, or else at the whole object. */
const first: any = Kind.Second;
const blocks: any = { first: names.main, second: [One, 1] };
@Component({ template: '', deferredImports: { first } as any })
export class ShorthandBlock {}
@Component({ template: '', deferredImports: blocks })
export class NamedBlocks {}
@Component({ template: '', deferredImports: { ...same(names), 'side-bar': [One, first], deep: same(1) } as any })
export class SpreadBlocks {}
@Component({ template: '', deferredImports: { 'first': names.main, ['second']: names.main } as any })
export class KeysOfBlocks {}
@Component({ template: '', deferredImports: { ...{ first: unknown() } } as any })
export class UnknownBlock {}

declare function unknown(): any;
