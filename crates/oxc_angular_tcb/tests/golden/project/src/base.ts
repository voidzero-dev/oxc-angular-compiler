/** What the components of the other files use. */
import {
  Component,
  Directive,
  EventEmitter,
  Input,
  Output,
  Pipe,
  PipeTransform,
} from '@angular/core'

export class Base {
  a: any
  b: any
  c: any
  items: any[] = []
  fn(...args: any[]): any {
    return args
  }
}

@Pipe({ name: 'fmt' })
export class Fmt implements PipeTransform {
  transform(value: unknown, ..._rest: unknown[]): any {
    return value
  }
}

/** Generic, so that its variable comes from a type constructor that takes the inputs. */
@Directive({ selector: '[gen]', exportAs: 'gen' })
export class Gen<T> {
  @Input() gen!: T
  @Input() genOther!: T
  value!: T
}

@Directive({ selector: '[guard]' })
export class Guard<T> {
  @Input() guard!: T
  @Input() guardElse: unknown
  static ngTemplateGuard_guard<T>(_dir: Guard<T>, _value: T): _value is NonNullable<T> {
    return true
  }
  static ngTemplateGuard_guardElse: 'binding'
}

/** The second input has the guard, which takes the span of the text of its value. */
@Directive({ selector: '[later]' })
export class Later {
  @Input() later: unknown
  @Input() laterIf: unknown
  static ngTemplateGuard_laterIf(_dir: Later, _value: unknown): _value is string {
    return true
  }
}

/** `two` has no output of its own for a two-way binding. */
@Directive({ selector: '[two]' })
export class Two {
  @Input() two: any
  @Input() other: any
  @Output() otherChange = new EventEmitter<any>()
}

/** For `hostDirectives`. */
@Directive({ inputs: ['shared', 'more'], outputs: ['sharedChange', 'ev'], exportAs: 'shared' })
export class Shared {
  shared: any
  more: any
  sharedChange = new EventEmitter<any>()
  ev = new EventEmitter<any>()
}

@Component({
  selector: 'app-slots, app-slots-alias',
  template:
    '<ng-content select="[x]" /><ng-content select=".a, b:not(.c)" /><ng-content />',
})
export class Slots {}
