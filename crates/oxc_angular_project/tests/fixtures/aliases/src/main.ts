import { ChangeDetectionStrategy, Component, Directive } from '@angular/core';
import { LibModule } from 'lib';
import { CallingModule } from 'lib/members';

import assigned = require('./assigned');
import required = require('./library');
import {
  extra,
  Inside,
  MergedAgain,
  NamesAgain,
  OfAlias,
  prefixed,
  Strategy as TheirStrategy,
  uiAgain,
} from './library';
import * as library from './library';

import all = library;
import ui = all.ui;
import OwnInside = ui.Inside;
import OwnNames = library.Names;
import OwnMerged = library.Merged;
import OBJECT = library.OBJECT;
import Again = library.ui.Again;
import suffixed = library.ui.suffixed;
// @ts-expect-error It has none.
import missing = library.missing;
// @ts-expect-error A property is no symbol of the constant.
import noMember = library.OBJECT.selector;
import Strategy = ChangeDetectionStrategy;

namespace own {
  export import TheirUi = library.ui;
  export import TheirMerged = library.Merged;
  export const selector = TheirUi.selector;
  export const constant = 'app-own';
}
import OwnUi = own.TheirUi;
import OfOwn = own.TheirMerged;
import constant = own.constant;
// @ts-expect-error TypeScript only looks for an enum or namespace there.
import ofConstant = constant;

/** What an alias of another file is. */
@Component({ selector: MergedAgain.selector, template: '{{ one }}', imports: [MergedAgain] })
export class ByMerged {}
@Component({ selector: NamesAgain.First, template: '{{ two }}' })
export class ByNames {}
@Component({ selector: uiAgain.selector, template: '{{ three }}' })
export class ByNamespace {}
@Component({ selector: Inside.selector, template: '<p inside="a"></p>', imports: [Inside] })
export class ByInside {}
@Component({ selector: OfAlias.selector + '-5', template: '<p merged="a"></p>', imports: [OfAlias] })
export class ByAlias {}
@Component({ selector: extra, template: '{{ six }}' })
export class ByExtra {}
@Component({ selector: prefixed('by'), template: '{{ seven }}' })
export class ByFunction {}

/** What an alias of the file is that starts with an import. */
@Component({ selector: ui.selector + '-7', template: '{{ eight }}' })
export class OfNamespace {}
@Component({ selector: OwnInside.selector + '-8', template: '{{ eight }}', imports: [OwnInside] })
export class OfInside {}
@Component({ selector: OwnNames.Second, template: '{{ nine }}' })
export class OfNames {}
@Component({
  selector: OwnMerged.selector + '-10',
  template: '<p merged="a"></p>',
  imports: [OwnMerged],
})
export class OfMerged {}
@Component({ selector: OBJECT.selector, template: '{{ twelve }}' })
export class OfConstant {}
@Component({ selector: Again.selector + '-13', template: '<p merged></p>', imports: [Again] })
export class OfAgain {}
@Directive({ selector: suffixed('[of]'), inputs: [{ name: 'suffixed', transform: suffixed }] })
export class OfFunction {
  suffixed: unknown;
}
@Component({ selector: assigned.selector, template: '{{ fourteen }}' })
export class OfAssigned {}
@Component({ selector: required.OBJECT.selector + '-15', template: '{{ fifteen }}' })
export class OfRequired {}
@Component({ selector: OwnUi.selector + '-16', template: '{{ sixteen }}' })
export class OfOwnNamespace {}
@Component({ selector: OfOwn.selector + '-17', template: '<p merged></p>', imports: [OfOwn] })
export class OfOwnClass {}
@Component({ selector: own.selector + '-18', template: '{{ eighteen }}' })
export class OfOwnValue {}

@Component({ selector: constant, template: '{{ nineteen }}' })
export class OfOwnConstant {}

/** What leads nowhere, or is no value of Angular for ngtsc. */
@Directive({ selector: missing })
export class OfMissing {}
@Directive({ selector: noMember })
export class OfNoMember {}
@Directive({ selector: ofConstant })
export class OfNoNamespace {}
@Directive({ selector: OwnInside as any })
export class OfClass {}
@Component({ template: '', changeDetection: Strategy.OnPush })
export class WithStrategy {}
@Component({ template: '', changeDetection: TheirStrategy.OnPush })
export class WithTheirStrategy {}

/** The package names the import of the NgModule by the type of what the call returns. */
@Component({
  selector: 'app-calling',
  template: '<lib-panel title="a" /><b [libTooltip]="1"></b>',
  imports: [LibModule, CallingModule],
})
export class Calling {}
