import { Directive, Input } from '@angular/core';

/** A file without a component keeps its types. */
@Directive({ selector: '[directive]' })
export class InScript {
  @Input() directive = 1;
}
