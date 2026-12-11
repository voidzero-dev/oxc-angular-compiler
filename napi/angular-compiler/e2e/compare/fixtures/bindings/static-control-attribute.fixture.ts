/**
 * Static `formControlName` / `ngModel` attributes. Angular's
 * `specializeControlProperties` treats them as `Attribute` ops, so they emit
 * `ɵɵcontrolCreate()` / `ɵɵcontrol()` like their bound forms.
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    name: 'static-form-control-name',
    category: 'bindings',
    description: 'A static formControlName emits control instructions',
    className: 'StaticFormControlNameComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-static-form-control-name',
  standalone: true,
  template: \`
    <form [formGroup]="group">
      <input type="text" formControlName="name" [id]="id">
      <span>{{ label }}</span>
      <input formControlName="email">
    </form>
  \`,
})
export class StaticFormControlNameComponent {
  group: any;
  id = 'x';
  label = 'l';
}
    `.trim(),
    expectedFeatures: ['ɵɵcontrolCreate(', 'ɵɵcontrol('],
  },
  {
    name: 'static-ng-model',
    category: 'bindings',
    description: 'A static ngModel attribute emits control instructions',
    className: 'StaticNgModelComponent',
    type: 'full-transform',
    sourceCode: `
import { Component } from '@angular/core';

@Component({
  selector: 'app-static-ng-model',
  standalone: true,
  template: \`
    <input name="a" ngModel [title]="t">
    @if (show) {
      <input name="b" ngModel>
    }
    <input *ngIf="show" ngModel>
    <ng-template ngModel formControlName="x"></ng-template>
    <ng-container ngModel></ng-container>
    <svg><g xlink:ngModel="x"></g></svg>
  \`,
})
export class StaticNgModelComponent {
  show = true;
  t = 't';
}
    `.trim(),
    expectedFeatures: ['ɵɵcontrolCreate(', 'ɵɵcontrol('],
  },
]
