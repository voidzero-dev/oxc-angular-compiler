import { CommonModule, NgIf } from '@angular/common';
import { Component, CUSTOM_ELEMENTS_SCHEMA, Directive, NgModule, NO_ERRORS_SCHEMA, Pipe } from '@angular/core';
import { LibModule, WidgetsModule } from 'lib';
import { LegacyModule, RolledModule } from 'lib/legacy';

import { provideShared, Shared, SharedModule, SharedPipe } from './shared';

@Component({
  selector: 'app-root',
  standalone: false,
  template: `<app-shared *ngIf="open" [value]="1 | shared" /><lib-panel title="a" />
    <app-item [item]="1" [libTooltip]="'text'" />`,
})
export class Root {
  open = true;
}

@Component({ selector: 'app-item', standalone: false, template: '{{ item | local }}', inputs: ['item'] })
export class Item {
  item = 0;
}

@Pipe({ name: 'local', standalone: false })
export class LocalPipe {
  transform(value: number): string {
    return `${value}`;
  }
}

@Directive({ selector: '[appAlone]' })
export class Alone {}

const DECLARATIONS = [Item, [LocalPipe]];

/** Calls that give a `ModuleWithProviders`, of a package and of this project. */
@NgModule({
  declarations: [Root, ...DECLARATIONS],
  imports: [CommonModule, SharedModule.forRoot(), LibModule.forRoot({ delay: 1 }), LegacyModule, Alone],
  exports: [Root, SharedModule, Alone],
  schemas: [CUSTOM_ELEMENTS_SCHEMA],
})
export class AppModule {}

/** Exports what it imports, and what another module exports for it. */
@NgModule({
  imports: [NgIf, WidgetsModule, provideShared()],
  exports: [NgIf, WidgetsModule, Shared, SharedPipe],
  schemas: [NO_ERRORS_SCHEMA],
})
export class FacadeModule {}

@Component({
  selector: 'app-user',
  imports: [FacadeModule, AppModule],
  template: '<app-shared *ngIf="true" [value]="1 | shared" /><app-item [item]="2" /><app-root />',
})
export class User {}

/** The type of the call has no useful type argument, but a literal with the module. */
@NgModule({ imports: [LibModule.configure()] })
export class ConfiguredModule {}

/** Without metadata. */
@NgModule()
export class EmptyModule {}
@NgModule({ id: 'empty', providers: [] })
export class IdModule {}

/** The classes of the NgModule are those that namespaces of its file export. */
@Component({ selector: 'app-rolled', imports: [RolledModule], template: '<b libRolled="a"></b><lib-panel title="b" />' })
export class RolledUp {}
