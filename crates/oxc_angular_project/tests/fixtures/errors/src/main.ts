import { CommonModule } from '@angular/common';
import { Component, Directive, Injectable, input, Input, NgModule, Pipe } from '@angular/core';
import {
  BrokenModule,
  IncompleteDeclarations,
  IncompleteExports,
  IncompleteHosts,
  Missing,
  MissingHosts,
} from 'lib/legacy';

import { Badge, LibModule } from 'lib';

import { First, Second } from './cycle';
import { Unknown } from './nowhere';

@Component({ selector: 'app-declared', standalone: false, template: '<i twice></i>' })
export class Declared {}
@Directive({ selector: '[twice]', standalone: false })
export class Twice {}
@Component({ selector: 'app-alone', template: '' })
export class Alone {}
@Pipe({ name: 'late', standalone: false })
export class LatePipe {
  transform(value: unknown) {
    return value;
  }
}
@Injectable()
export class Service {}
export class Plain {
  @Input() value = 1;
}

/** Declares what is standalone, what another module declares, and what is no directive. */
@NgModule({ declarations: [Declared, Twice, Alone, Service] })
export class DeclaringModule {}
@NgModule({ declarations: [Twice], exports: [Twice] })
export class OtherModule {}

/** Imports what is not standalone or no module, and exports what it does not have. */
@NgModule({ imports: [Declared, LatePipe, Service, Missing], exports: [Alone, Declared, Service] })
export class ImportingModule {}

/** Errors in what is imported. */
@NgModule({ imports: [DeclaringModule, BrokenModule, CommonModule], exports: [BrokenModule] })
export class TransitiveModule {}
@Component({ selector: 'app-transitive', imports: [TransitiveModule], template: '{{ missing }}' })
export class Transitive {}

/** Imports of a component that are none, or not standalone. */
@Component({ selector: 'app-imports', imports: [Declared, Twice, LatePipe, Service, Plain], template: '<app-declared />' })
export class Imports {}
@Component({ selector: 'app-dynamic', imports: [Unknown, ...Unknown.LIST], template: '{{ missing }}' })
export class Dynamic {}
@Component({ selector: 'app-string', imports: 'CommonModule', template: '{{ missing }}' })
export class NotAList {}
@Component({ selector: 'app-old', standalone: false, imports: [CommonModule], template: '{{ missing }}' })
export class OldWithImports {}

/** In no module: every name of its template is unknown, but there is a scope to check. */
@Component({ selector: 'app-orphan', standalone: false, template: '<app-alone /><app-any />{{ 1 | late }}' })
export class Orphan {}

@NgModule({ imports: [First, Second] })
export class CycleModule {}
@Component({ selector: 'app-cycle', imports: [First], template: '' })
export class Cycle {}

@Directive({ selector: '[appBase]', hostDirectives: [Twice, Alone, Plain, Unknown] })
export class BadHosts {}
@Directive({ selector: '[appExtends]' })
export class ExtendsPlain extends Plain {}

/** Metadata of a wrong type, and members that cannot be inputs. */
enum Names {
  Exported = 'exported',
}
@Directive({ selector: '[appEnum]', exportAs: Names.Exported })
export class EnumExport {}
@Directive({ selector: '[appPrivate]' })
export class PrivateSignal {
  private readonly secret = input('');
}
@Component({ selector: 'app-calls', imports: [LibModule.forRoot(), Alone], template: '{{ missing }}' })
export class Calls {}
@Component({ selector: 'app-defer', imports: [Alone], deferredImports: [Alone], template: '{{ missing }}' })
export class DeferList {}
@Directive({ selector: '[appNested]', hostDirectives: [{ directive: Badge, inputs: ['tooltip', 'none'] }] })
export class BadMapping {}
@Component({ selector: 'app-uses', imports: [EnumExport, PrivateSignal, BadMapping, Transitive], template: '<i appEnum appPrivate></i>' })
export class UsesErrors {}

/** A list of an NgModule or `hostDirectives` that cannot be read leaves a class without metadata. */
@Component({ selector: 'app-lost', standalone: false, template: '<app-alone />' })
export class Lost {}
@NgModule({ declarations: [Lost], imports: [Alone, Unknown] })
export class UnreadableModule {}
@NgModule({ imports: [UnreadableModule, Alone], exports: [Alone] })
export class UsesUnreadable {}
@Component({ selector: 'app-unreadable', imports: [UnreadableModule, BadHosts, Alone], template: '{{ missing }}' })
export class ImportsUnreadable {}
@Directive({ selector: '[appBadBase]' })
export class ExtendsBadHosts extends BadHosts {}
@Component({ selector: 'app-uses-unreadable', imports: [UsesUnreadable, ExtendsBadHosts], template: '<i appBadBase></i>' })
export class Unreadable {}

/** The same in declaration files, where only `exports` and the host directives count. */
@Component({ selector: 'app-exports', imports: [IncompleteExports], template: '<lib-panel />' })
export class UsesExports {}
@Component({ selector: 'app-declarations', imports: [IncompleteDeclarations], template: '<lib-panel />' })
export class UsesDeclarations {}
@Component({ selector: 'app-hosts', imports: [IncompleteHosts], template: '<i libIncomplete></i>' })
export class UsesHosts {}
@Component({ selector: 'app-missing-hosts', imports: [MissingHosts], template: '<i libMissing></i>' })
export class UsesMissingHosts {}
