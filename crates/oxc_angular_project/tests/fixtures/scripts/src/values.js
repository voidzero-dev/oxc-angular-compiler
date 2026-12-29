export const selector = 'app-script';
export const HOST = { role: 'button' };
export function make(name) {
  return 'app-' + name;
}
export class Names {
  static first = 'app-first';
}
export default 'app-default';
/** @type {'a' | 'b'} */
export let changed = 'a';
export * from './module.mjs';
export { other as renamed } from './module.mjs';
