import type { Length } from 'units';

import { Point } from './point';

export type Kind = 'a' | 'b';
export interface Options {
  kind: Kind;
}
export function toKind(value: Kind | Length): Kind {
  return value === 'a' ? 'a' : 'b';
}
export function toPoint(value: Point | Options): number {
  return 'kind' in value ? 0 : value.x;
}
export const convert = {};
