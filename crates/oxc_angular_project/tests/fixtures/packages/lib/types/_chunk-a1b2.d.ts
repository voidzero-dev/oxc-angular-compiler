import * as i0 from '@angular/core';
import { ElementRef, ModuleWithProviders, TemplateRef } from '@angular/core';
import * as i1 from './_tree';
import * as i2 from './_pipes';

interface TooltipConfig {
  delay?: number;
}

/** Without `exportAs`, inputs with a transform, a method and a private member. */
declare class Tooltip {
  private readonly host;
  static ngAcceptInputType_disabled: unknown;
  readonly text: i0.InputSignal<string>;
  readonly size: i0.InputSignalWithTransform<number, unknown>;
  disabled: boolean;
  protected level: number;
  readonly fixed: string;
  'aria-label': string;
  readonly shown: i0.OutputEmitterRef<void>;
  show(): void;
  protected hide(): void;
  static create(): Tooltip;
  static ɵfac: i0.ɵɵFactoryDeclaration<Tooltip, never>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Tooltip, "[libTooltip]", never, { "text": { "alias": "libTooltip"; "required": true; "isSignal": true; }; "size": { "alias": "size"; "required": false; "isSignal": true; }; "disabled": { "alias": "disabled"; "required": false; }; "level": { "alias": "level"; "required": false; }; "fixed": { "alias": "fixed"; "required": false; }; "aria-label": { "alias": "aria-label"; "required": false; }; "gone": { "alias": "gone"; "required": false; }; }, { "shown": "shown"; }, never, never, true, never>;
}

declare class Sortable<T extends { id: string }, C extends TooltipConfig = TooltipConfig> {
  constructor(host: ElementRef, template: TemplateRef<{ $implicit: T }>);
  items: readonly T[];
  config: C;
  static ngTemplateGuard_items: 'binding';
  static ngTemplateGuard_config(dir: Sortable<any, any>, value: unknown): value is TooltipConfig;
  static ngTemplateContextGuard<T extends { id: string }, C extends TooltipConfig>(dir: Sortable<T, C>, ctx: unknown): ctx is { $implicit: T };
  static ɵdir: i0.ɵɵDirectiveDeclaration<Sortable<any, any>, "[libSortable], table[sortable]", ["libSortable", "sortable"], { "items": { "alias": "libSortable"; "required": false; }; "config": { "alias": "config"; "required": false; }; }, {}, ["rows"], never, true, never>;
}

declare class Badge {
  static ɵcmp: i0.ɵɵComponentDeclaration<Badge, "lib-badge", ["badge"], { "count": { "alias": "count"; "required": true; }; }, { "cleared": "clear"; }, never, ["*", "[badgeIcon]"], true, [{ directive: typeof Tooltip; inputs: { "libTooltip": "tooltip"; "size": "size"; }; outputs: { "shown": "tooltipShown"; }; }]>;
}

declare class LibModule {
  static forRoot(config?: TooltipConfig): ModuleWithProviders<LibModule>;
  static configure(): ModuleWithProviders<any> & { ngModule: typeof LibModule };
  static ɵmod: i0.ɵɵNgModuleDeclaration<LibModule, [typeof i1.LegacyRow], [typeof Tooltip, typeof Badge], [typeof Tooltip, typeof Badge, typeof i1.LegacyRow, typeof i1.TreeModule, typeof i2.PluralPipe]>;
  static ɵinj: i0.ɵɵInjectorDeclaration<LibModule>;
}

export { Badge as B, LibModule as L, Sortable as S, Tooltip as T };
export type { TooltipConfig };
