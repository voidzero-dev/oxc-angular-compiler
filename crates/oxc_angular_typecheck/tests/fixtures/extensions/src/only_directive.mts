import { Directive, Input } from '@angular/core';

@Directive({ selector: '[only]' })
export class OnlyDirective {
  @Input() only = 1;
}
