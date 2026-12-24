import { Component, Directive, Input, Pipe } from '@angular/core';

@Component({ template: '{{ label }}' })
export class Button {
  @Input() label = '';
}
@Directive({ selector: '[never]', hostDirectives: [] })
export class Bold {
  @Input() weight = '';
}
@Pipe({ name: 'ignored' })
export class Upper {
  transform(value: string): string {
    return value.toUpperCase();
  }
}
