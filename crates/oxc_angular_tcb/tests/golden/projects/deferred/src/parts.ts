import { Component, Input, Pipe } from '@angular/core';

@Component({ selector: 'app-chart', template: '' })
export class Chart {
  @Input() data = 0;
}
@Component({ selector: 'app-table', template: '' })
export class Table {}
@Pipe({ name: 'loud' })
export class Loud {
  transform(value: string) {
    return value;
  }
}
