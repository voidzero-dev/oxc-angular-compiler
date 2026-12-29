import { Component, Directive, NgModule } from '@angular/core';
import DefaultPanel, { LegacyModule, Panel as LegacyPanel } from 'lib/legacy';
import { WidgetsModule } from 'lib';

import { Circle as Round, Everything } from './shapes';
import { Exported, viaFunction } from './names';

/** Not exported: its block has to be in this file, or next to a copy of it. */
@Component({ selector: 'app-inline', template: '{{ value }}' })
class Inline {
  value = 1;
}

@Directive({ selector: '[appPrivate]', inputs: ['appPrivate'] })
class Private {
  appPrivate = 1;
}
@Directive({ selector: '[appLater]' })
class ExportedLater {}
@Directive({ selector: '[appTwice]' })
export class Twice {}

/** Uses a class that is not exported here, and ones with other names outside of their files. */
@Component({
  selector: 'app-user',
  imports: [Inline, Private, ExportedLater, Twice, Round, Everything, Exported, viaFunction()],
  template: `<app-inline /><i [appPrivate]="1" appLater appTwice></i><app-circle [radius]="1" /><app-square [side]="1" />
    <app-names />`,
})
export class User {}

/** Classes of a package that its entry point does not export, or exports with another name. */
@Component({
  selector: 'app-package',
  imports: [LegacyModule, LegacyPanel, DefaultPanel, WidgetsModule],
  template: `<b libHidden [value]="'a'"></b><lib-panel title="a" /><tr libRow [index]="1"></tr>`,
})
export class PackageUser {}

/** A generic component that is not exported, and an exported one in a namespace. */
@Component({ selector: 'app-generic', template: '{{ value }}' })
class Generic<T extends { id: string }> {
  value!: T;
}
export namespace space {
  @Component({ selector: 'app-space', template: '<app-generic />', imports: [Generic] })
  export class Spaced {}
}

@NgModule({ imports: [User, PackageUser] })
export class AppModule {}

export { ExportedLater as Renamed, Twice as Second };
