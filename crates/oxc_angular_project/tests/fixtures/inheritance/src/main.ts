import { Component, ContentChildren, Directive, ElementRef, EventEmitter, input, Input, model, Output, output, QueryList, TemplateRef, viewChild, ViewChild } from '@angular/core';
import { Tooltip, tree } from 'lib';
import { Panel } from 'lib/legacy';

import { Base, Disableable, mixin, Undecorated } from './base';

/** Two levels, in another file. */
@Directive({ selector: '[appDerived]', inputs: ['late: lateAlias'] })
export class Derived extends Base<string> {
  late = 1;
  @Input('renamed') override shared = '';
  @Output() readonly own = new EventEmitter<string>();
  static ngAcceptInputType_late: string | number;
  protected ownMethod() {}
  override method() {}
}

/** Bases that are not known, or have no metadata. */
@Directive({ selector: '[appMixin]' })
export class Mixed extends mixin(Base) {
  @Input() mixed = 1;
}
@Directive({ selector: '[appUndecorated]' })
export class FromUndecorated extends Undecorated {
  @Input() own = 1;
}

/** Bases in packages. */
@Component({ selector: 'app-node', template: '' })
export class Node extends tree.TreeNode<number> {}
@Component({ selector: 'app-panel', template: '', standalone: true })
export class OwnPanel extends Panel {
  @Input() own = 1;
}
@Directive({ selector: 'tr[appRow]' })
export class Row extends tree.LegacyRow {}

/** A structural directive by its base class. */
@Directive()
export abstract class Structural<C> {
  constructor(readonly template: TemplateRef<C>) {}
}
@Directive({ selector: '[appRepeat]' })
export class Repeat extends Structural<{ $implicit: number }> {
  readonly appRepeat = input.required<number>();
  static ngTemplateContextGuard(dir: Repeat, ctx: unknown): ctx is { $implicit: number } {
    return true;
  }
}

// ----------------------------------------------------------------- host directives

@Directive({ selector: '[appFocus]', host: { '(focus)': 'focus()' } })
export class Focus {
  readonly mode = input<string>();
  readonly active = model(false);
  readonly focused = output<void>();
  focus() {}
}

/** One with a base class, and with a host directive of its own. */
@Directive({ hostDirectives: [{ directive: Focus, inputs: ['mode: focusMode', 'active'], outputs: ['focused'] }] })
export class Trap extends Disableable {
  @Input() trap = true;
}

const TRAP = { directive: Trap, inputs: ['trap', 'disabled: trapDisabled'] };

@Component({
  selector: 'app-dialog',
  hostDirectives: [TRAP, Focus, { directive: Tooltip, inputs: ['libTooltip: hint'] }],
  template: '<ng-content />',
})
export class Dialog {}

/** The host directives of a base class come first. */
@Component({ selector: 'app-alert', hostDirectives: [Disableable], template: '' })
export class Alert extends Dialog {}

@Component({
  selector: 'app-user',
  imports: [Derived, Mixed, FromUndecorated, Node, OwnPanel, Repeat, Dialog, Alert],
  template: `<i appDerived [lateAlias]="1" [renamed]="'a'" [base]="'b'" (own)="done($event)"></i>
    <i appMixin [mixed]="1" [base]="2"></i><i appUndecorated [own]="1" [plain]="2"></i>
    <app-node [treeNode]="1" indent="2" /><app-panel [title]="3" [own]="4" [indent]="5" />
    <b *appRepeat="3; let n">{{ n.toFixed() }}</b>
    <app-dialog [trap]="true" [trapDisabled]="false" hint="a" (focused)="done(1)" />
    <app-alert [trap]="true" [disabled]="true" />`,
  host: { '[title]': 'name', '(click)': 'done($event)' },
})
export class User {
  name = '';
  done(value: unknown) {}
}
