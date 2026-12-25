import { DatePipe } from '@angular/common';

import { Button, Ripple } from './widgets';

const PREFIX = 'app';
export const SELECTOR = `${PREFIX}-computed`;
export const enum Names {
  Exported = 'computed',
}
export const EXPORT_AS = { value: 'computed, second' };
export const COMMON = [DatePipe, Button];
export const ALL = [...COMMON, Ripple];
export const GROUPS = { actions: [Button, Ripple], text: { pipes: [DatePipe] } };
export function group(...parts: unknown[]) {
  return parts;
}
