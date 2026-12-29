import { Component, Directive, Input } from '@angular/core';

import again, { fn, object as sameObject, text as sameText } from './again';
import toLength from './arrow';
import Unnamed from './class';
import make from './function';
import expression from './function_expression';
import list from './list';
import method from './method';
import Named from './named_class';
import named from './named_function';
import object, * as whole from './object';
import overloads from './overloads';
import worth from './parameter';
import text from './text';

/** A default export without a name is a function or a value like any other. */
@Component({ selector: make('one'), template: '{{ one }}' })
export class ByFunction {}
@Component({ selector: named('two'), template: '{{ two }}' })
export class ByNamed {}
@Component({ selector: again('three'), template: '{{ three }}' })
export class ByAgain {}
@Component({ selector: fn.default('four'), template: '{{ four }}' })
export class ByNamespace {}
@Component({ selector: object.selector, template: '{{ five }}', host: object.host })
export class ByObject {}
@Component({ selector: text, template: '<p known [known]="1"></p>', imports: object.imports })
export class ByText {}
@Component({ selector: sameText + '-again', template: '<p known></p>', imports: [list()] })
export class ByList {}
@Component({ selector: whole.default.selector + '-whole', template: '{{ eight }}' })
export class ByWhole {}
@Component({ selector: object.make('nine'), template: '<p named></p>', imports: [Named] })
export class ByMethod {}
@Component({ selector: Named.selector, template: '{{ ten }}' })
export class ByStatic {}

@Directive({ selector: '[transforms]' })
export class Transforms {
  @Input({ transform: worth }) one = 1;
  @Input({ transform: toLength }) two = 1;
  @Input({ transform: expression }) three = 1;
  @Input({ transform: object.toLength }) four = 1;
  @Input({ transform: sameObject.toLength }) five = 1;
}

/** An implementation with overloads is none for a transform. */
@Directive({ selector: overloads('six') })
export class Overloads {
  @Input({ transform: overloads }) one = 1;
}

/** What they are where they are wrong. */
@Directive({ selector: make as any })
export class Function {}
@Directive({ selector: toLength as any })
export class Arrow {}
@Directive({ selector: expression as any })
export class Expression {}
@Directive({ selector: object as any })
export class WholeObject {}
@Directive({ selector: method.selector })
export class WithMethod {}
@Directive({ selector: Unnamed as any })
export class UnnamedClass {}
@Directive({ selector: Unnamed.selector })
export class UnnamedStatic {}
@Directive({ selector: toLength('a') as any })
export class CalledArrow {}
@Component({ selector: 'a', template: '<p unnamed></p>', imports: [Unnamed] })
export class ImportsUnnamed {}
@Directive({ selector: 'b', host: { a: make as any } })
export class Host {}

@Component({
  selector: 'app-main',
  template: `
    <app-one /><app-two /><app-three /><app-four /><app-object /><app-object-text />
    <app-object-text-again /><app-object-whole /><app-nine /><app-class />
    <p transforms one="1" two="1" three="1" four="1" five="1"></p>
  `,
  imports: [
    ByFunction,
    ByNamed,
    ByAgain,
    ByNamespace,
    ByObject,
    ByText,
    ByList,
    ByWhole,
    ByMethod,
    ByStatic,
    Transforms,
  ],
})
export class Main {}
