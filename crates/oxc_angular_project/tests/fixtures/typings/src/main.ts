import { booleanAttribute, Component, Directive, EventEmitter, inject, input, Input, model, numberAttribute, Output, output, TemplateRef, ɵNgFieldDirective } from '@angular/core';
import { AsyncPipe, NgForOf, NgIf } from '@angular/common';
import { Sortable, Tooltip } from 'lib';

import { Bounds, Called, Global, Imported, Inlined, Mapped, Spaced, TypeQuery, ViaNamespace } from './bounds';
import { Entity, Kind, parse, type Parser } from './models';

/** What a member's declaration says of an input. */
@Directive({ selector: '[appFields]', inputs: ['listed', 'missing: gone', { name: 'object', alias: 'theObject', required: true, transform: booleanAttribute }] })
export class Fields {
  listed = '';
  object = false;
  @Input() plain?: string;
  @Input('alias') aliased = 1;
  @Input() private secret = 1;
  @Input() protected guarded = 1;
  @Input() readonly fixed = 1;
  @Input() 'aria-label' = '';
  @Input() 'quoted' = '';
  @Input({ required: true }) needed!: string;
  @Input({ transform: numberAttribute }) size = 1;
  @Input({ transform: (value: string | number) => Number(value) }) inline = 1;
  @Input({ transform: parse }) parsed: Entity | null = null;
  @Input({ transform: Fields.toKind }) kind: Kind = 'a';
  @Input() set accessor(value: string) {}
  get accessor() {
    return '';
  }
  static ngAcceptInputType_plain: string | null | undefined;
  static ngAcceptInputType_signal: string;
  static readonly ngAcceptInputType_fixed: unknown;

  readonly signal = input<string>();
  readonly aliasedSignal = input(1, { alias: 'other' });
  readonly requiredSignal = input.required<Entity>();
  readonly transformed = input(false, { transform: booleanAttribute });
  protected readonly guardedSignal = input('');
  readonly two = model(1);
  readonly requiredTwo = model.required<string>({ alias: 'both' });

  @Output() readonly changed = new EventEmitter<string>();
  @Output('renamed') readonly named = new EventEmitter<void>();
  readonly sent = output<number>({ alias: 'send' });

  static toKind(value: unknown): Kind {
    return value === 'a' ? 'a' : 'b';
  }
  static create() {}
  open() {}
  protected closed() {}
  private never() {}
  #hidden() {}
  'quoted method'() {}
  get getter() {
    return 1;
  }
}

/** Guards, one of them inherited by no one, and one that is not a guard. */
@Directive({ selector: '[appUnless]' })
export class Unless<T> {
  @Input() appUnless!: T;
  @Input() appUnlessElse?: TemplateRef<unknown>;
  @Input() appUnlessOther?: string;
  readonly template = inject<TemplateRef<{ $implicit: T }>>(TemplateRef);
  static ngTemplateGuard_appUnless: 'binding';
  static ngTemplateGuard_appUnlessOther: 'other';
  static ngTemplateGuard_appUnlessElse(dir: Unless<any>, value: unknown): value is TemplateRef<unknown> {
    return true;
  }
  static ngTemplateContextGuard<T>(dir: Unless<T>, ctx: unknown): ctx is { $implicit: T } {
    return true;
  }
}
/** Its context guard is not a method. */
@Directive({ selector: '[appProperty]' })
export class PropertyGuard {
  constructor(template: TemplateRef<unknown>) {}
  static ngTemplateContextGuard = (dir: PropertyGuard, ctx: unknown): ctx is object => true;
}

@Directive({ selector: '[appQuery]' })
export class Queried<T extends typeof parse, const K extends string = 'k'> {
  @Input() appQuery?: T;
  readonly key = input<K>();
}

@Directive({ selector: '[appField]', inputs: ['field'] })
export class Field {
  readonly [ɵNgFieldDirective]!: true;
  field = 1;
}

/** A component with a type parameter, which every kind of the above is used in. */
@Component({
  selector: 'app-user',
  imports: [Fields, Unless, PropertyGuard, Bounds, Global, ViaNamespace, Queried, NgForOf, NgIf, Sortable, Tooltip, AsyncPipe],
  template: `<i appFields listed="a" [gone]="1" [theObject]="'x'" needed="b" size="2" [inline]="'3'" [parsed]="'{}'" [kind]="1"
      [plain]="null" [alias]="2" [secret]="1" [guarded]="1" [fixed]="1" [aria-label]="'c'" [quoted]="'q'" [accessor]="'a'"
      [signal]="'s'" [other]="3" [requiredSignal]="entity" [transformed]="'t'" [(two)]="count" [(both)]="text"
      (changed)="text = $event" (renamed)="reset()" (send)="count = $event"></i>
    <b *appUnless="entity; else none; let e">{{ e.id }}</b><ng-template #none />
    <i appBounds [a]="count" [b]="shape" [c]="'id'" [appGlobal]="[count]" [appSpace]="entity"></i><i [appQuery]="parser" [key]="'k'"></i>
    <b *libSortable="items; let item">{{ item.id }}</b><b [libTooltip]="text" [size]="'1'"></b>`,
})
export class User<T extends Entity> {
  entity!: T;
  items!: T[];
  shape!: Entity & { nested: Entity[] };
  parser!: Parser;
  count = 1;
  text = '';
  reset() {}
}

interface Local {
  unexported: string;
}
/** Its type parameter cannot be named elsewhere, nor can the bounds of the directives it uses. */
@Component({ selector: 'app-inline', imports: [Inlined, Spaced, Imported, TypeQuery, Called, Mapped], template: '<i [appInlined]="value" [appSpaced]="{ width: 1 }"></i>' })
export class InlineUser<T extends Local> {
  value!: T;
}
