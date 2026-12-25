import { Component, Directive, Input, NgModule, ViewChild } from '@angular/core';

import { One } from './classes';
import { choose, list, same } from './functions';
import { MAIN } from './names';

/** What has no value is a reference to itself, which is true: here, and for a function elsewhere. */
declare const own: any;
declare class OwnClass {}
declare function ownFunction(): void;
declare namespace OwnNamespace {
  const inner: string;
}
class Static {
  declare static readonly member: string;
}

@Directive({ selector: 'a' })
export class OwnPredicate {
  @ViewChild(choose<any>(own, 1, MAIN)) a: unknown;
  @ViewChild(choose<any>(same(own), MAIN, 1)) b: unknown;
}
@Directive({ selector: 'a' })
export class OwnTransform {
  @Input({ transform: choose<any>(own, 1, MAIN) }) a: unknown;
}
@Component({ template: choose<any>(own, '{{ one }}', 1) })
export class OwnTemplate {
  one = 1;
}
@Component({ template: choose<any>(OwnClass, '{{ one }}', 1), styles: choose<any>(ownFunction, MAIN, 1) })
export class OtherTemplate {
  one = 1;
}
@Component({ template: choose<any>(OwnNamespace, 1, '') })
export class NamespaceTemplate {}
@Component({ template: choose<any>(Static.member, 1, '') })
export class StaticTemplate {}
@NgModule({ exports: choose<any>([own][0], list(One), 1) })
export class OwnExports {}

/** So is what no file of the project declares. Only a type checker can say what it is in an error. */
@Directive({ selector: 'a' })
export class GlobalPredicate {
  @ViewChild(choose<any>(document, MAIN, 1)) a: unknown;
  @ViewChild(choose<any>(same(location), MAIN, 1)) b: unknown;
}
@Component({ template: choose<any>(document, '{{ one }}', 1), styles: choose<any>(String, MAIN, 1) })
export class GlobalTemplate {
  one = 1;
}
@Component({ template: choose<any>(fetch, '', 1), styles: choose<any>(parseInt, '', 1) })
export class GlobalFunctions {}
@NgModule({ exports: choose<any>([document][0], list(One), 1) })
export class GlobalExports {}
