import {
  Component,
  Directive,
  HostBinding,
  HostListener,
  Input,
  input,
  NgModule,
  Output,
  Pipe,
  ViewChild,
} from '@angular/core';

import * as classes from './classes';
import { CYCLE } from './cycle';
import * as calls from './functions';
import { choose, helpers, Names, toText } from './functions';
import {
  ALL,
  COMMON,
  DEEP,
  EVENT,
  functions,
  HOSTS,
  Kind,
  LATER,
  MAIN,
  names2,
  One,
  options,
  REST,
  SCHEMA,
  SCHEMAS,
  SECOND,
  Shared,
  TITLE,
  Two,
  withPrefix,
} from './index';

/** Members of enums of `@angular/core`, by themselves, in objects and in modules. */
const { changeDetection } = options;
@Component({ selector: 'app-options', template: '', changeDetection, encapsulation: options.encapsulation })
export class Options {}
@Component({
  selector: 'app-namespace',
  template: ' ',
  changeDetection: classes.options.changeDetection,
  preserveWhitespaces: classes.options['preserveWhitespaces'],
})
export class OptionsOfNamespace {}

/** Lists: spreads, `concat`, calls, static members, `forwardRef`. */
@Component({
  selector: `${names2.PREFIX}-spread`,
  imports: [...COMMON, ...ALL],
  template: '<b *ngIf="x" [one]="x" [two]="x">{{ x | three }}</b>',
})
export class Spread {
  x = '';
}
@Component({ selector: 'app-concat', imports: ALL.concat(LATER as any), template: '<b later></b>' })
export class Concat {}
@Component({ selector: 'app-call', imports: functions.list(One, functions.choose(false, One, Two)), template: '<b [two]="1"></b>' })
export class Called {}
@Component({ selector: 'app-static', imports: Shared.imports.slice(), template: '<b [one]="1"></b>' })
export class StaticMember {}
@Component({ selector: 'app-readonly', imports: classes.LIBRARY, template: '' })
export class Readonly {}

/** Names that are computed in other files. */
@Component({ selector: withPrefix('called'), template: '' })
export class SelectorOfCall {}
@Component({ selector: Names.of('static') + `, ${Kind.Cell}, [${names2.names['side-bar']}]`, template: '' })
export class SelectorOfMember {}
@Pipe({ name: helpers.prefixed('pipe', 'my') })
export class PipeOfCall {
  transform(value: unknown) {
    return value;
  }
}
@Directive({
  selector: `[${MAIN}],[${DEEP}],[${SECOND}],[${REST}]`,
  exportAs: choose(true, `${Kind.Row}`, 'other'),
  host: {
    [`(${EVENT})`]: 'go()',
    [`[${TITLE}]`]: `${MAIN}`,
    [`${Kind.Row}`]: Kind.Row + '',
    class: names2.names.main,
  },
  hostDirectives: HOSTS,
  inputs: [`${MAIN}: ${DEEP}`, { name: 'x', alias: names2.TITLE, transform: toText }],
  outputs: ['changed'].concat(functions.list('opened')),
})
export class Fields {
  main = '';
  x: unknown;
  go() {}
}
@Directive({ selector: '[members]' })
export class Members {
  @Input(TITLE) a = '';
  @Input({ alias: names2.names.main, required: options.preserveWhitespaces, transform: toText }) b = '';
  @Output(EVENT + 'ed') c: unknown;
  @HostBinding(`attr.${TITLE}`) d = '';
  @HostListener(EVENT, ['$event'].concat(names2.REST)) onClick() {}
  @ViewChild(MAIN, { static: options.preserveWhitespaces }) e: unknown;
  @ViewChild(One) f: unknown;
  g = input('', { alias: 'literal' });
  /** Its name in this file is only on the way through the other one. */
  @Input({ transform: CYCLE.transform }) h = '';
}
export const OWN = toText;
function own(value: any): any {
  return value;
}
@Directive({ selector: '[parameters]' })
export class Parameters {
  /** Its name in this file is the parameter of a function. */
  @Input({ transform: own(helpers.toText) }) a = '';
  /** What cannot be told is a predicate as it is. */
  @ViewChild(calls.later(One)) b: unknown;
}

/** Schemas, in a component and in an NgModule. */
@Component({ selector: 'app-schemas', schemas: SCHEMAS, template: '<x-y></x-y>' })
export class SchemasOfComponent {}
@Component({ selector: 'app-declared', standalone: !options.preserveWhitespaces, template: '<nothing [x]="1" />' })
export class Declared {}
@NgModule({ declarations: [Declared], imports: ALL, exports: [Declared, ...ALL], schemas: [SCHEMA] })
export class Module {}
