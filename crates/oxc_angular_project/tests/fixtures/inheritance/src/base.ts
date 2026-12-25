import { booleanAttribute, ContentChildren, Directive, EventEmitter, HostBinding, HostListener, Input, Output, QueryList, ViewChild } from '@angular/core';

@Directive()
export abstract class Root {
  @Input({ alias: 'root', transform: booleanAttribute }) rootInput = false;
  @Input() shared = '';
  @Output() readonly rootChange = new EventEmitter<boolean>();
  @ViewChild('ref') ref: unknown;
}

@Directive({ outputs: ['meta: metaAlias'] })
export abstract class Base<T> extends Root {
  @Input() base!: T;
  @Input() readonly fixed = 1;
  readonly meta = new EventEmitter<T>();
  @ContentChildren('items') items!: QueryList<unknown>;
  static ngAcceptInputType_base: unknown;
  @HostBinding('class.on') isOn = true;
  @HostListener('click', ['$event']) onClick(event: MouseEvent) {}
  method() {}
  private hidden() {}
}

@Directive()
export class Disableable {
  @Input({ transform: booleanAttribute }) disabled = false;
}

/** No decorator, but members that are used by classes that have one. */
export class Undecorated {
  @Input() plain = 1;
}

export function mixin<T extends abstract new (...args: any[]) => object>(base: T): T {
  return base;
}
