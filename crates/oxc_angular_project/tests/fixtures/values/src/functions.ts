import { forwardRef } from '@angular/core';
import { PREFIX } from './names';

export function prefixed(name: string, prefix = PREFIX) {
  return `${prefix}-${name}`;
}
export function join(first: string, ...rest: string[]) {
  return [first, rest[0], rest.length];
}
export function list<T>(...entries: T[]): T[] {
  return entries;
}
export function choose<T>(condition: boolean, yes: T, no: T): T {
  return condition ? yes : no;
}
export function toText(value: unknown): string {
  return String(value);
}
export class Names {
  static readonly prefix = PREFIX;
  private static hidden = prefixed('hidden');
  static of(name: string) {
    return Names.prefix + '-' + name;
  }
}
export const helpers = { prefixed, list, toText };
export function same(value: any): any {
  return value;
}
export function held(value: any): any {
  return { value };
}
export function later(type: any): any {
  return forwardRef(() => type);
}
