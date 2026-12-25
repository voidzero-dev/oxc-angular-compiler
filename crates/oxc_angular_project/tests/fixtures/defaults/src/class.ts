import { Directive, Input } from '@angular/core';

/** No class for ngtsc, since it has no name. */
@Directive({ selector: '[unnamed]' })
export default class {
  static selector = 'app-class';
  @Input() unnamed = 1;
}
