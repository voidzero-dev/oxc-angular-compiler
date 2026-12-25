import { Component, Directive } from '@angular/core';

import declared, { default as declaredAgain } from './declared';
import * as wholeDeclared from './declared';
import exported from './exported.cjs';
import * as whole from './exported.cjs';
import marked from './marked.cjs';
import module from './module.mjs';
import names from './names.cjs';
import object from './object.cjs';
import * as through from './through_default';
import withDefault from './with_default.cjs';

/** The default export of a CommonJS module is all of it, and that of a declaration file without one. */
@Component({ selector: exported.known + '-default', template: '{{ one }}' })
export class ByExported {}
@Component({ selector: names.first + '-default', template: '{{ two }}' })
export class ByNames {}
@Component({ selector: through.exported.known + '-through', template: '{{ three }}' })
export class ByReExported {}
@Component({ selector: through.NAMES.second + '-through', template: '{{ four }}' })
export class ByConstant {}
@Component({ selector: withDefault.text + '-with-default', template: '{{ five }}' })
export class ByWithDefault {}
@Component({ selector: `${declared.Kind.First}`, template: '{{ six }}' })
export class ByDeclared {}
@Component({ selector: `${declaredAgain.Kind.First}-again`, template: '{{ seven }}' })
export class ByDeclaredAgain {}
@Component({ selector: `${through.declared.Kind.First}-through`, template: '{{ eight }}' })
export class ByReExportedDeclared {}

/** What is a property has no value. */
@Directive({ selector: exported.text })
export class Property {}
@Directive({ selector: object.text })
export class PropertyOfObject {}
@Directive({ selector: declared.text })
export class DeclaredText {}
@Directive({ selector: declared.Known.of })
export class DeclaredStatic {}
@Directive({ selector: exported as any })
export class Whole {}
@Directive({ selector: '[a]', host: { a: exported.text } })
export class Host {}
@Directive({ selector: '[b]', host: { a: exported as any } })
export class WholeHost {}
@Directive({ selector: '[c]', host: { a: declared as any } })
export class DeclaredHost {}

/** A module has no such default export, and neither has one that says that it was one. */
@Directive({ selector: (module as any).text })
export class OfModule {}
@Directive({ selector: marked.text })
export class Marked {}
@Directive({ selector: '[d]', host: { a: marked as any } })
export class MarkedHost {}

/** It is no export of the namespace. */
@Directive({ selector: '[e]', host: { a: (whole as any).default } })
export class DefaultOfNamespace {}
@Directive({ selector: '[f]', host: { a: (wholeDeclared as any).default } })
export class DefaultOfDeclared {}
@Directive({ selector: '[g]', host: { a: (through.all as any).default } })
export class DefaultOfReExported {}
