// A project whose `@angular/core` is not installed. Nothing that is imported from it has a value.
import {
  booleanAttribute,
  ChangeDetectionStrategy,
  Component,
  Directive,
  forwardRef,
  Input,
  NgModule,
  NgZone,
  ViewEncapsulation,
} from '@angular/core'
import { CommonModule } from '@angular/common'
import { toText } from './transforms'

@Directive({ selector: '[local]' })
export class Local {}

@Component({ selector: 'app-encapsulated', template: '', encapsulation: ViewEncapsulation.None })
export class Encapsulated {}

@Component({
  selector: 'app-pushed',
  template: '',
  changeDetection: ChangeDetectionStrategy.OnPush,
  encapsulation: ViewEncapsulation.None,
})
export class Pushed {}

@Component({ selector: 'app-imports', template: '', imports: [CommonModule, Local] })
export class Imports {}

@Component({ selector: 'app-forward', template: '', imports: [forwardRef(() => Local)] })
export class Forward {}

@Directive({ selector: '[transform]' })
export class Transform {
  @Input({ transform: booleanAttribute }) disabled = false
}

// A transform comes before what the class injects, and before what only a component has.
@Component({
  selector: 'app-order',
  template: '',
  imports: [CommonModule],
  changeDetection: ChangeDetectionStrategy.OnPush,
})
export class Order {
  @Input({ transform: booleanAttribute }) disabled = false

  constructor(readonly zone: NgZone) {}
}

@Component({ selector: 'app-injected', template: '', imports: [CommonModule] })
export class Injected {
  @Input({ transform: toText }) text = ''

  constructor(readonly zone: NgZone) {}
}

@NgModule({ imports: [CommonModule, Local], exports: [Local] })
export class AppModule {}
