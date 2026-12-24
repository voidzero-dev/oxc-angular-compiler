import { Component, Directive } from '@angular/core';

import { TAIL } from './texts';

/** With escapes, and a character of two units before the errors. */
@Component({
  selector: 'app-inline',
  template: `😀 é \u{1F600} \n {{ one two }}
    <p [title]="'\`' three">{{ four | }}</p>
    @if (five six) { <b></b> }`,
})
export class Inline {}

@Component({ selector: 'app-line', template: '\'<p>\'{{ one \n two }}</p>\t<p (click)="go("></p>' })
export class Line {}

/** Computed: its positions are those in the value. */
@Component({
  selector: 'app-computed',
  template: '<p>{{ one two }}</p>\n' + TAIL,
})
export class Computed {}

@Component({ selector: 'app-external', templateUrl: './part.html' })
export class External {}

/** An error of the parser of HTML. */
@Component({ selector: 'app-open', templateUrl: './open.html' })
export class Open {}

@Component({
  selector: 'app-host',
  template: '{{ value }}',
  host: { '[title]': 'value', '(click)': 'go()' },
})
export class Host {
  value = 'v';
  go() {}
}

@Directive({ selector: '[appHost]', host: { '[title]': 'value' } })
export class HostDirective {
  value = 'v';
}
