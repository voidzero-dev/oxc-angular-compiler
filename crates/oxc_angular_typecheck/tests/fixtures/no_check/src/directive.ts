import { Directive, Input } from '@angular/core'

@Directive({ selector: '[shared]' })
export class Shared {
  @Input() shared = ''
}
