import { CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';
import * as module from './whole_values';
import { transform } from './whole_values';

const arrow = (value: string) => value;

export const together: any = { ...module };
export const short: any = { name: 'a', transform };
export const byName: any = { name: 'a', arrow, transform: arrow };
export const member: any = { name: 'a', transform: module.transform };

export const listed: any = { x: [] };
export const wrongSchemas: any = [1];
export const dynamicSchemas: any = [[<any>CUSTOM_ELEMENTS_SCHEMA]];

export function take(from: any): any {
  return from.x;
}
