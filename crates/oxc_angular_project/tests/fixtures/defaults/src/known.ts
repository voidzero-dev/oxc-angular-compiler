import { Directive, Input } from '@angular/core';

@Directive({ selector: '[known]' })
export class Known {
  @Input() known = 1;
}
