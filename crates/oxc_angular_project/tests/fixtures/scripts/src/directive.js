import { Directive, Input } from '@angular/core';

@Directive({ selector: '[script]' })
export class Script {
  @Input() script = 1;
}
