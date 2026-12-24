import * as i0 from '@angular/core';

export declare class PluralPipe implements i0.PipeTransform {
  transform(value: number, one: string, many: string): string;
  static ɵpipe: i0.ɵɵPipeDeclaration<PluralPipe, "plural", true>;
}
export declare class OldPipe {
  transform(value: string): string;
  static ɵpipe: i0.ɵɵPipeDeclaration<OldPipe, "old">;
}
