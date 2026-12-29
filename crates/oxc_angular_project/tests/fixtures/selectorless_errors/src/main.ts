import { Component } from '@angular/core';

@Component({ template: '' })
export class Part {}

/** A selectorless component has to be standalone, and has no lists. */
@Component({ standalone: false, template: '<Part />' })
export class NotStandalone {}
@Component({ template: '<Part />', imports: [] })
export class WithImports {}
@Component({ template: '<Part />', deferredImports: {} })
export class WithDeferredImports {}
@Component({ templateUrl: './part.html', imports: [Part] })
export class WithFile {}
@Component({ template: '<p></p>', imports: [Part] })
export class NotSelectorless {}
