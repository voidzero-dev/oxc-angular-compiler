import { Component, Directive, NgModule, Pipe } from '@angular/core';

import { FirstModule } from './first';
import lists, { Hidden, Shown } from './names';
import { SecondModule } from './second';

@Component({ selector: 'app-names', imports: [Shown, Hidden], template: '<i appShown appHidden></i>' })
export class Names {}
@Component({ selector: 'app-default', imports: [lists.shown], template: '<i appShown></i>' })
export class Default {}

@Directive({ selector: '[appAlone]', inputs: ['value'] })
export class Alone {
  value = 1;
}

/** One scope for all classes of an NgModule: with the host directives of the first that is checked. */
@Directive({ selector: '[appBroken]', standalone: false, hostDirectives: [{ directive: Alone, inputs: ['none'] }] })
export class Broken {}
/** With an error in its decorator nobody looks at the host directives. */
@Component({
  selector: 'app-poisoned',
  standalone: false,
  imports: [Shown],
  hostDirectives: [{ directive: Alone, inputs: ['none'] }],
  template: '<i appAlone></i>',
})
export class Poisoned {}
@Component({
  selector: 'app-checked',
  standalone: false,
  hostDirectives: [{ directive: Alone, inputs: ['value'] }],
  template: '<app-other [value]="1" />',
})
export class Checked {}
@Component({ selector: 'app-other', standalone: false, hostDirectives: [Shown], template: '<app-checked [value]="2" />' })
export class Other {}
@NgModule({ declarations: [Other, Checked, Broken] })
export class HostsModule {}
@NgModule({ declarations: [Poisoned] })
export class PoisonedModule {}

/** The error for what an NgModule has names the NgModule. */
@Pipe({ name: 'appDeclared', standalone: false })
export class DeclaredPipe {
  transform = (value: unknown) => value;
}
@NgModule({ declarations: [DeclaredPipe] })
export class PipeModule {}
@Component({ selector: 'app-uses-pipe', imports: [DeclaredPipe, Other], template: '' })
export class UsesPipe {}

@NgModule({ imports: [FirstModule, SecondModule] })
export class CycleModule {}
