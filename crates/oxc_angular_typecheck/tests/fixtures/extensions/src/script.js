import { Component, Directive, Input, Pipe } from '@angular/core';

/** The errors of ngtsc itself are the same as in TypeScript. */
@Component({
  selector: 'app-script',
  template: '{{ value }} {{ missing }} <p [unknown]="1"></p> {{ 1 | missing }}',
})
export class Script {
  @Input() value = 'a';
}

@Directive({ selector: missing() })
export class WrongSelector {}

@Pipe({ name: 'script' })
export class ScriptPipe {
  transform(value) {
    return value + 1;
  }
}
