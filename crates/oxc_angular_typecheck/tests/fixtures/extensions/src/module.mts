import { Component, Directive, Input } from '@angular/core';

/**
 * The type-check file has the path of the source, so ngtsc does not see the types of the classes.
 * What has nothing to do with them is checked.
 */
@Component({
  selector: 'app-module',
  template: `{{ value.missing }} {{ missing }} {{ 1 - 'a' }}
    <input #input /> {{ input.missing }} <p [unknown]="1"></p>`,
})
export class InModule {
  @Input() value = 'a';
}

@Directive({ selector: '[next]' })
export class NextToComponent<T> {
  @Input() next!: T;
  @Input() other!: T;
}
