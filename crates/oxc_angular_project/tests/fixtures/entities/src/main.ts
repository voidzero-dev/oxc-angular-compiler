import { Component, Directive, Input } from '@angular/core';

import { first as againFirst, text as againText } from './again';
import assertion from './of/assertion';
import cast from './of/cast';
import classInObject from './of/class_in_object';
import deep from './of/deep';
import make from './of/function';
import Known from './of/known';
import member from './of/member';
import memberInSpace from './of/member_in_space';
import memberOfAlias from './of/member_of_alias';
import method from './of/method';
import methodInSpace from './of/method_in_space';
import none from './of/none';
import own from './of/own';
import ownAlias from './of/own_alias';
import ownMember from './of/own_member';
import ownObject from './of/own_object';
import ownSpace from './of/own_space';
import parentheses from './of/parentheses';
import property from './of/property';
import propertyInSpace from './of/property_in_space';
import ofUnnamed from './of/property_of_unnamed';
import satisfied from './of/satisfied';
import space from './of/space';
import first, * as whole from './of/static';
import staticInSpace from './of/static_in_space';
import staticOfAlias from './of/static_of_alias';
import staticOfUnnamed from './of/static_of_unnamed';
import through from './of/through';
import variable from './of/variable';

/**
 * `export default a.b` exports what `a.b` declares, and not its value: what a
 * variable, a function or a class is, but of a property only a reference to it.
 */
@Component({ selector: variable, template: '{{ one }}' })
export class ByVariable {}
@Component({ selector: againText + '-again', template: '{{ two }}' })
export class ByVariableAgain {}
@Component({ selector: make('three'), template: '{{ three }}' })
export class ByFunction {}
@Component({ selector: space, template: '{{ four }}' })
export class BySpace {}
@Component({ selector: ownSpace, template: '{{ five }}' })
export class ByOwnSpace {}
@Component({ selector: cast + '-cast', template: '{{ six }}' })
export class ByCast {}
@Component({ selector: parentheses + '-parentheses', template: '{{ seven }}' })
export class ByParentheses {}
@Component({ selector: method() + '-by-method', template: '{{ eight }}' })
export class ByMethod {}
@Component({ selector: methodInSpace() + '-method', template: '{{ nine }}' })
export class ByMethodInSpace {}
@Component({ selector: 'app-known', template: '<p known></p>', imports: [Known] })
export class ByKnown {}

/** References to a property. */
@Directive({ selector: first })
export class Static {}
@Directive({ selector: againFirst })
export class StaticAgain {}
@Directive({ selector: whole.default })
export class StaticOfAll {}
@Directive({ selector: through })
export class StaticThrough {}
@Directive({ selector: property })
export class Property {}
@Directive({ selector: deep })
export class Deep {}
@Directive({ selector: member })
export class Member {}
@Directive({ selector: memberInSpace })
export class MemberInSpace {}
@Directive({ selector: propertyInSpace })
export class PropertyInSpace {}
@Directive({ selector: own })
export class Own {}
@Directive({ selector: ownObject })
export class OwnObject {}
@Directive({ selector: ownMember })
export class OwnMember {}
@Directive({ selector: classInObject.first })
export class ClassInObject {}

@Directive({ selector: staticInSpace })
export class StaticInSpace {}
@Directive({ selector: staticOfAlias })
export class StaticOfAlias {}
@Directive({ selector: memberOfAlias })
export class MemberOfAlias {}
@Directive({ selector: ownAlias })
export class OwnAlias {}
@Directive({ selector: ofUnnamed })
export class OfUnnamed {}
@Directive({ selector: staticOfUnnamed })
export class StaticOfUnnamed {}

/** ngtsc does not know this syntax. */
@Directive({ selector: assertion })
export class Assertion {}
@Directive({ selector: satisfied })
export class Satisfied {}

/** A `host` can have what is not known, but no reference. */
@Directive({ selector: 'a', host: { one: first } })
export class HostStatic {}
@Directive({ selector: 'a', host: { one: member } })
export class HostMember {}
@Directive({ selector: 'a', host: { one: variable } })
export class HostVariable {}

/** Values like any other. */
@Directive({ selector: none })
export class None {}

@Directive({ selector: 'c' })
export class Transforms {
  @Input({ transform: make }) one = '';
  @Input({ transform: method as any }) two = '';
}

@Component({
  selector: 'app-main',
  template: `
    <app-variable /><app-variable-again /><app-three /><app-space /><app-own-space />
    <app-first-cast /><app-first-parentheses /><app-made-by-method /><app-known />
  `,
  imports: [
    ByVariable,
    ByVariableAgain,
    ByFunction,
    BySpace,
    ByOwnSpace,
    ByCast,
    ByParentheses,
    ByMethod,
    ByKnown,
  ],
})
export class Main {}
