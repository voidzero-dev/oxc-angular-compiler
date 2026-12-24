import { Component, input } from '@angular/core';

@Component({ selector: 'app-circle', template: '{{ radius() }}' })
export class Circle<T extends number = number> {
  readonly radius = input<T>();
}
