import { Component, Directive, HostListener, Input, NgModule, Output, Pipe, ViewChild } from '@angular/core';

import { DIRECTIVES, LATER, One, options, Three } from './classes';
import * as functions from './functions';
import { helpers, join, Names, prefixed } from './functions';
import { Kind, MAIN, names, names2, REST } from './index';
import {
  broken,
  body,
  Destructured,
  later,
  LIST,
  modules,
  nested,
  others,
  Space,
  spread,
  unpacked,
  UNTYPED,
} from './wrong';

/** Values that ngtsc cannot tell, each with the way to the reason in the other file. */
@Component({ selector: body(), template: '' })
export class Body {}
@Component({ selector: prefixed(broken), template: '' })
export class Argument {}
@Component({ selector: `${later.name}`, template: '' })
export class Later {}
@Component({ selector: unpacked({ name: 'x' }), template: '' })
export class Unpacked {}
@Component({ selector: Space.NAME, template: '' })
export class OfNamespace {}
@Component({ selector: Names.of.name, template: '' })
export class OfMethod {}
@Component({ selector: prefixed.name, template: '' })
export class OfFunction {}
@Component({ selector: Destructured, template: '' })
export class OfPattern {}
@Component({ selector: MAIN ?? 'x', template: '' })
export class Coalesced {}
@Directive({ selector: '[key]', host: { [nested.deep.key]: 'x', [UNTYPED]: 'y' } })
export class Key {}

@Directive({ selector: '[key-of-enum]', host: { [Kind.Row]: 'x' } })
export class KeyOfEnum {}

/** Values of a wrong type. */
@Directive({ selector: names })
export class SelectorOfObject {}
@Directive({ selector: Kind.First })
export class SelectorOfNumber {}
@Directive({ selector: '[a]', exportAs: DIRECTIVES, inputs: join('a', 'b') as string[] })
export class Inputs {}
@Directive({ selector: '[b]', outputs: join('a', 'b') as string[] })
export class Outputs {}
@Directive({ selector: '[c]', host: { '[title]': One } })
export class HostOfClass {}
@Directive({ selector: '[d]', host: { '(click)': names2 } as any })
export class HostOfModule {}
@Pipe({ name: Kind, pure: names.main as any })
export class WrongPipe {}
@Pipe({ name: 'pure', pure: names.main as any })
export class Impure {}

/** Members. */
@Directive({ selector: '[e]' })
export class WrongAlias {
  @Input(names as any) a: unknown;
}
@Directive({ selector: '[f]' })
export class WrongTransform {
  @Input({ transform: One as any }) a: unknown;
}
@Directive({ selector: '[unnamed]' })
export class UnnamedTransform {
  @Input({ transform: helpers.toText }) a: unknown;
}
@Directive({ selector: '[unnamed-property]' })
export class UnnamedProperty {
  @Input({ transform: functions.held(helpers.toText).value }) a: unknown;
}
@Directive({ selector: '[options]' })
export class WrongOptions {
  @ViewChild(One, { static: names.main as any, descendants: options as any }) a: unknown;
}
@Directive({ selector: '[key]', inputs: [{ [nested.deep.key]: 1, name: 'a' }] as any })
export class WrongKey {
  a: unknown;
}
@Directive({ selector: '[g]' })
export class WrongOutput {
  @Output(REST[7]) a: unknown;
  @HostListener('click', [Kind.First] as any) b() {}
}
@Directive({ selector: '[h]' })
export class WrongListener {
  @HostListener(broken) a() {}
}

/** Lists of classes. */
@Component({ selector: 'app-list', imports: [LIST, spread], template: '' })
export class WrongImports {}
@Component({ selector: 'app-modules', imports: modules.concat(functions), template: '' })
export class ModuleAsImport {}
@Component({ selector: 'app-schemas', schemas: [names] as any, template: '' })
export class WrongSchemas {}
@Component({ selector: 'app-options', changeDetection: options as any, template: '' })
export class WrongStrategy {}
@NgModule({ declarations: [One], imports: [LIST], schemas: LIST })
export class DeclaresStandalone {}
@NgModule({ imports: [LATER, Three], exports: [names.main], schemas: [One] as any })
export class WrongExports {}
@Component({ selector: others, template: '' })
export class OfRest {}
@Component({ hostDirectives: names as any, changeDetection: 7 as any, template: '' })
export class HostDirectivesFirst {}
@Component({ hostDirectives: [One], changeDetection: names.main as any, template: '' })
export class ChangeDetectionLast {}
@Component({ schemas: functions.list(<any>One, []) as any, template: '' })
export class SchemasOfCall {}
@Directive({ selector: '[enum]', host: { class: Kind.First as any } })
export class EnumInHost {}
@NgModule({ bootstrap: functions.same(names) })
export class WrongBootstrap {}
@Component({ selector: 'app-booted', template: '' })
export class Booted {}
@NgModule({ bootstrap: [Booted], schemas: names as any })
export class BootstrapsStandalone {}
