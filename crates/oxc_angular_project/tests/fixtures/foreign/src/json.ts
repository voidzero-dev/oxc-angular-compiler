import { Component, Directive, Input } from '@angular/core';

import * as all from './all_json';
import data, { alias, list, nested, version } from './data.json';
import * as namespace from './data.json';
import * as items from './list.json';
import withDefault from './with_default.json';
import * as through from './through_json';

/**
 * A JSON file. The type checker declares its properties, but they have no value for ngtsc: each is a
 * reference to a declaration. The file itself is no module, and nothing is known of it.
 */

/** An attribute can have a value that nobody knows, but not a reference. */
@Component({ selector: 'a-1', template: '{{ one }}', host: { 'data-version': namespace.version } })
export class NamespaceHost {}
@Component({ selector: 'a-2', template: '{{ one }}', host: { 'data-version': data.version } })
export class DefaultHost {}
@Component({ selector: 'a-3', template: '{{ one }}', host: { 'data-version': version } })
export class NamedHost {}
@Component({ selector: 'a-4', template: '{{ one }}', host: { 'data-version': `v${version}` } })
export class TextHost {}
@Component({ selector: 'a-5', template: '{{ one }}', host: { data: namespace as any } })
export class WholeHost {}
@Component({ selector: 'a-6', template: '{{ one }}', host: { 'data-version': nested.deep[0] } })
export class NestedHost {}
@Component({ selector: 'a-7', template: '{{ one }}', host: { 'data-version': through.VERSION } })
export class ConstantHost {}
@Component({ selector: 'a-8', template: '{{ one }}', host: { 'data-version': through.OF_NAMESPACE } })
export class NamespaceConstantHost {}
@Component({ selector: 'a-9', template: '{{ one }}', host: { 'data-version': through.OF_DEFAULT } })
export class DefaultConstantHost {}
@Component({ selector: 'b-1', template: '{{ one }}', host: through.HOST })
export class ObjectHost {}
@Component({ selector: 'b-2', template: '{{ one }}', host: { ...through.WRONG_HOST } })
export class WrongObjectHost {}
@Component({ selector: 'b-3', template: '{{ one }}', host: { 'data-version': through.returned() } })
export class ReturnedHost {}
@Component({ selector: 'b-4', template: '{{ one }}', host: { a: through.Static.ofNamespace } })
export class StaticHost {}
@Component({ selector: 'b-5', template: '{{ one }}', host: { a: through.Static.version } })
export class WrongStaticHost {}
@Component({ selector: 'b-6', template: '{{ one }}', host: { a: through.star.version } })
export class StarHost {}
@Component({ selector: 'b-7', template: '{{ one }}', host: { a: through.data.version } })
export class ExportedHost {}
@Component({ selector: 'b-8', template: '{{ one }}', host: { a: through.renamed } })
export class RenamedHost {}
@Component({ selector: 'b-9', template: '{{ one }}', host: { a: withDefault as any } })
export class DefaultPropertyHost {}
@Component({ selector: 'c-1', template: '{{ one }}', host: { a: (all as any).version } })
export class AllHost {}
@Component({ selector: 'c-2', template: '{{ one }}', host: { '[title]': namespace.version } })
export class PropertyHost {}

/** Why something has no value. */
@Directive({ selector: version })
export class Named {}
@Directive({ selector: namespace.version })
export class OfNamespace {}
@Directive({ selector: data.version })
export class OfDefault {}
@Directive({ selector: namespace as any })
export class Whole {}
@Directive({ selector: data as any })
export class WholeDefault {}
@Directive({ selector: nested.deep[0] })
export class Nested {}
@Directive({ selector: `[${version}]` })
export class Text {}
@Directive({ selector: namespace['a-b'] })
export class Quoted {}
@Directive({ selector: items[0] })
export class Item {}
@Directive({ selector: withDefault.version })
export class OfDefaultProperty {}
@Directive({ selector: through.VERSION })
export class Constant {}
@Directive({ selector: through.OF_NAMESPACE })
export class NamespaceConstant {}
@Directive({ selector: through.LIST[0] })
export class ListConstant {}
@Directive({ selector: through.NAMESPACE.version })
export class WholeConstant {}
@Directive({ selector: through.star.version })
export class Star {}
@Directive({ selector: through.data as any })
export class Exported {}
@Directive({ selector: through.same(version) })
export class Argument {}
@Directive({ selector: 'a', exportAs: list as any })
export class List {}
@Directive({ selector: 'a', exportAs: { ...namespace }.version })
export class Spread {}
/** A declaration is a value that is there. */
@Directive({ selector: version ? 'a' : 'b' })
export class Condition {}

/** An input is not wrong for a name that nobody knows, and has its own name then. */
@Directive({ selector: 'input-1', inputs: [{ name: 'one', alias }] })
export class ReferencedAlias {
  one = 1;
}
@Directive({ selector: 'input-2', inputs: [{ name: 'one', alias: data.alias }] })
export class UnknownAlias {
  one = 1;
}
@Directive({ selector: 'input-3', inputs: [{ name: 'one', required: data.alias as any }] })
export class UnknownRequired {
  one = 1;
}
@Directive({ selector: 'input-4' })
export class DecoratorAlias {
  @Input({ alias: data.alias }) one = 1;
  @Input({ alias }) two = 1;
  @Input({ required: namespace.alias as any }) three = 1;
}
@Component({
  template: `
    <input-1 [one]="2" [other]="2" /><input-2 [one]="2" [other]="2" /><input-3 [one]="2" />
    <input-4 [one]="2" [two]="2" [other]="2" />
  `,
  imports: [ReferencedAlias, UnknownAlias, UnknownRequired, DecoratorAlias, NamespaceHost, TextHost],
})
export class Uses {}
