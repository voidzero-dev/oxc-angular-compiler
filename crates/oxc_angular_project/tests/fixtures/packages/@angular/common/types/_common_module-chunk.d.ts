import * as i0 from '@angular/core';
import { NgIterable, PipeTransform, TemplateRef, ViewContainerRef } from '@angular/core';

declare class NgClass {
  set klass(value: string);
  set ngClass(value: string | string[] | Set<string> | null | undefined);
  ngDoCheck(): void;
  static ɵfac: i0.ɵɵFactoryDeclaration<NgClass, never>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgClass, "[ngClass]", never, { "klass": { "alias": "class"; "required": false; }; "ngClass": { "alias": "ngClass"; "required": false; }; }, {}, never, never, true, never>;
}

declare class NgForOfContext<T, U extends NgIterable<T> = NgIterable<T>> {
  $implicit: T;
  ngForOf: U;
  index: number;
}
declare class NgForOf<T, U extends NgIterable<T> = NgIterable<T>> {
  private _viewContainer;
  set ngForOf(ngForOf: (U & NgIterable<T>) | undefined | null);
  set ngForTrackBy(fn: (index: number, item: T) => unknown);
  set ngForTemplate(value: TemplateRef<NgForOfContext<T, U>>);
  constructor(_viewContainer: ViewContainerRef, _template: TemplateRef<NgForOfContext<T, U>>);
  ngDoCheck(): void;
  static ngTemplateContextGuard<T, U extends NgIterable<T>>(dir: NgForOf<T, U>, ctx: any): ctx is NgForOfContext<T, U>;
  static ɵfac: i0.ɵɵFactoryDeclaration<NgForOf<any, any>, never>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgForOf<any, any>, "[ngFor][ngForOf]", never, { "ngForOf": { "alias": "ngForOf"; "required": false; }; "ngForTrackBy": { "alias": "ngForTrackBy"; "required": false; }; "ngForTemplate": { "alias": "ngForTemplate"; "required": false; }; }, {}, never, never, true, never>;
}

declare class NgIf<T = unknown> {
  constructor(_viewContainer: ViewContainerRef, templateRef: TemplateRef<NgIfContext<T>>);
  set ngIf(condition: T);
  set ngIfThen(templateRef: TemplateRef<NgIfContext<T>> | null);
  set ngIfElse(templateRef: TemplateRef<NgIfContext<T>> | null);
  static ngTemplateGuard_ngIf: 'binding';
  static ngTemplateContextGuard<T>(dir: NgIf<T>, ctx: any): ctx is NgIfContext<Exclude<T, false | 0 | '' | null | undefined>>;
  static ɵfac: i0.ɵɵFactoryDeclaration<NgIf<any>, never>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgIf<any>, "[ngIf]", never, { "ngIf": { "alias": "ngIf"; "required": false; }; "ngIfThen": { "alias": "ngIfThen"; "required": false; }; "ngIfElse": { "alias": "ngIfElse"; "required": false; }; }, {}, never, never, true, never>;
}
declare class NgIfContext<T = unknown> {
  $implicit: T;
  ngIf: T;
}

declare class NgTemplateOutlet<C = unknown> {
  constructor(_viewContainerRef: ViewContainerRef);
  ngTemplateOutletContext: C | null | undefined;
  ngTemplateOutlet: TemplateRef<C> | null | undefined;
  static ɵfac: i0.ɵɵFactoryDeclaration<NgTemplateOutlet<any>, never>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgTemplateOutlet<any>, "[ngTemplateOutlet]", never, { "ngTemplateOutletContext": { "alias": "ngTemplateOutletContext"; "required": false; }; "ngTemplateOutlet": { "alias": "ngTemplateOutlet"; "required": false; }; }, {}, never, never, true, never>;
}

declare class AsyncPipe implements PipeTransform {
  transform<T>(obj: Promise<T> | null | undefined): T | null;
  static ɵfac: i0.ɵɵFactoryDeclaration<AsyncPipe, never>;
  static ɵpipe: i0.ɵɵPipeDeclaration<AsyncPipe, "async", true>;
}
declare class DatePipe implements PipeTransform {
  transform(value: Date | string | number, format?: string): string | null;
  static ɵfac: i0.ɵɵFactoryDeclaration<DatePipe, [null, { optional: true; }]>;
  static ɵpipe: i0.ɵɵPipeDeclaration<DatePipe, "date", true>;
}

declare class CommonModule {
  static ɵfac: i0.ɵɵFactoryDeclaration<CommonModule, never>;
  static ɵmod: i0.ɵɵNgModuleDeclaration<CommonModule, never, [typeof NgClass, typeof NgForOf, typeof NgIf, typeof NgTemplateOutlet, typeof AsyncPipe, typeof DatePipe], [typeof NgClass, typeof NgForOf, typeof NgIf, typeof NgTemplateOutlet, typeof AsyncPipe, typeof DatePipe]>;
  static ɵinj: i0.ɵɵInjectorDeclaration<CommonModule>;
}

export { AsyncPipe, CommonModule, DatePipe, NgClass, NgForOf, NgForOfContext, NgIf, NgIfContext, NgTemplateOutlet };
