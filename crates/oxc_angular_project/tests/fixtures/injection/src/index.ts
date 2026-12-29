export * from './types';
export { Shape as Renamed } from './types';
export type { Service as OnlyType } from './types';
import { Directive } from '@angular/core';
import { Between } from './types';
@Directive()
export class Decorated extends Between {}
