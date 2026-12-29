import { Component, Input } from '@angular/core';

@Component({ selector: 'app-square', template: '{{ side }}' })
export default class Square {
  @Input() side = 1;
}
