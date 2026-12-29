import { Component, Directive, input, output } from '@angular/core';

@Component({ selector: 'app-button, button[appButton]', template: '<ng-content />' })
export class Button {
  readonly kind = input<'plain' | 'raised'>('plain');
  readonly pressed = output<MouseEvent>();
}

@Directive({ selector: '[appRipple]', exportAs: 'ripple, appRipple' })
export class Ripple {}
