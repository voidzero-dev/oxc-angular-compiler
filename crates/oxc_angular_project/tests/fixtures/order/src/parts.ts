import { Directive } from '@angular/core';

@Directive({ selector: '[appHidden]' })
export class Hidden {}
@Directive({ selector: '[appShown]' })
export class Shown {}
