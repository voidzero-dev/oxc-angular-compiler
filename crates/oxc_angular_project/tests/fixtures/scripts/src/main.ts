import { Component, Directive } from '@angular/core';

import { Script } from './directive';
import { element } from './element';
import { host, known, text } from './exported.cjs';
import * as exported from './exported.cjs';
import { first, second } from './names.cjs';
import { host as objectHost, text as objectText } from './object.cjs';
import value, { HOST, changed, make, Names, other, renamed, selector } from './values';
import * as values from './values.js';

/** The values of a JavaScript file of the program are known like others. */
@Component({ selector, template: '{{ one }}', host: HOST })
export class ByConstant {}
@Component({ selector: make('two'), template: '{{ two }}' })
export class ByFunction {}
@Component({ selector: Names.first, template: '{{ three }}' })
export class ByStatic {}
@Component({ selector: value, template: '{{ four }}' })
export class ByDefault {}
@Component({ selector: other, template: '{{ five }}' })
export class ByOther {}
@Component({ selector: renamed + '-6', template: '{{ six }}' })
export class ByRenamed {}
@Component({ selector: element, template: '{{ seven }}' })
export class ByElement {}
@Component({ selector: values.make('eight'), template: '{{ eight }}' })
export class ByNamespace {}

/** Also what a CommonJS module exports by the name that it has for it. */
@Component({ selector: known, template: '{{ nine }}' })
export class ByKnown {}
@Component({ selector: exported.known + '-10', template: '{{ ten }}' })
export class ByKnownInNamespace {}
@Component({ selector: first, template: '{{ eleven }}' })
export class ByFirst {}
@Component({ selector: second, template: '<p [script]="1"></p>', imports: [Script] })
export class BySecond {}

/** Everything else there is a property without a value. */
@Directive({ selector: text })
export class ByText {}
@Directive({ selector: exported.text })
export class ByTextInNamespace {}
@Directive({ selector: objectText })
export class ByObject {}
@Directive({ selector: '[a]', host })
export class WithHost {}
@Directive({ selector: '[b]', host: objectHost })
export class WithObjectHost {}
@Directive({ selector: '[c]', host: { role: host.role, title: objectHost.role } })
export class WithRole {}
@Directive({ selector: '[d]', host: { title: text } })
export class WithTitle {}
@Directive({ selector: changed })
export class ByChanged {}
