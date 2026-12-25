import { Component, Directive, forwardRef, NgModule, Type } from '@angular/core';
import { ON_PUSH, Strategy } from 'lib/members';
import * as unnamed from 'lib/unnamed';
import { MODULES } from 'lib/unnamed';

import { choose, later, list, same } from './functions';
import * as functions from './functions';

/** The file can use a class of another one by the name of a constant, whatever its value needs. */
const byElement = MODULES[0];
const byCall = same(MODULES[0]);
const byNamespace = functions.same(unnamed.MODULES[0]);
const byCondition = byCall ? MODULES[0] : null;
const byLogic = (MODULES.length === 1 && MODULES[0]) as Type<unknown>;
const byName = byCall;
const held = { module: same(MODULES[0]) };
const [byPattern] = same(MODULES);
class Holder {
  static readonly module = same(MODULES[0]);
}

@Component({ template: '', imports: [byElement] })
export class ByElement {}
@Component({ template: '', imports: [byCall] })
export class ByCall {}
@Component({ template: '', imports: [byNamespace] })
export class ByNamespace {}
@Component({ template: '', imports: [byCondition!] })
export class ByCondition {}
@Component({ template: '', imports: [byLogic] })
export class ByLogic {}
@Component({ template: '', imports: [byName] })
export class ByName {}
@Component({ template: '', imports: [byPattern] })
export class ByPattern {}
@Component({ template: '', imports: list(byCall) })
export class ByArgument {}
@Component({ template: '', imports: functions.list(same(byElement)) })
export class ByArguments {}
@Component({ template: '', imports: [held.module] })
export class NoNameInObject {}
@Component({ template: '', imports: [Holder.module] })
export class NoNameInClass {}
@Component({ template: '', imports: [same(MODULES[0])] })
export class NoNameOfCall {}
@Component({ template: '', imports: list(MODULES[0]) })
export class NoNameOfArgument {}
@Component({ template: '', imports: [forwardRef(() => byCall)] })
export class NoNameOfForwardRef {}
@NgModule({ imports: [byCall], exports: [held.module] })
export class NoNameInModule {}
@NgModule({ imports: [byCall], exports: [byCondition!] })
export class NamesInModule {}

/** An error is at the first identifier in the expression that names the class. */
class Plain {}
@Directive({ selector: 'a', standalone: false })
export class Declared {}
const plain = same(Plain);
const again = plain;
const declared = same(Declared);
@Component({ template: '', imports: [plain] })
export class PlainConstant {}
@Component({ template: '', imports: [again, same(again), [same(declared)]] })
export class PlainAgain {}
@Component({ template: '', imports: list(same(plain), choose(true, declared, plain)) })
export class PlainArguments {}
@Component({ template: '', imports: [{ plain }.plain, same({ plain }).plain, [same([plain])[0]]] })
export class PlainInObject {}
@NgModule({ declarations: [Declared, plain], imports: [byCall] })
export class PlainInModule {}
@NgModule({ imports: [list(declared), same(plain)] })
export class PlainImported {}
@NgModule({ providers: [same(plain)], bootstrap: [plain] })
export class PlainBootstrap {}
@Directive({ selector: 'a', hostDirectives: [plain, { directive: same(declared) }] })
export class PlainHosts {}
/** An NgModule itself is the place if the expression has no name of the class. */
const laterDeclared = later(Declared);
@NgModule({ declarations: [laterDeclared] })
export class DeclaresLater {}
@NgModule({ declarations: list(forwardRef(() => laterDeclared)) })
export class DeclaresForwardRef {}
@NgModule({ declarations: [same(declared)] })
export class DeclaresConstant {}

/** What a type query of a member of an enum is. */
@Component({ template: '', changeDetection: ON_PUSH })
export class OfMember {}
@Component({ template: '', changeDetection: Strategy.OnPush })
export class OfEnum {}
