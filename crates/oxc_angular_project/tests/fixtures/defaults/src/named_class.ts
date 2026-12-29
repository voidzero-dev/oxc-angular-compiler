import { Directive, Input } from '@angular/core';

@Directive({ selector: '[named]' })
export default class Named {
  static selector = 'app-class';
  @Input() named = 1;
}
