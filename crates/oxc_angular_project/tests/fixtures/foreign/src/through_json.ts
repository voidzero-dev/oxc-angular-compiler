import data, { version, list } from './data.json';
import * as namespace from './data.json';

/** The values of a JSON file, as constants of another file. */
export const VERSION = version;
export const OF_NAMESPACE = namespace.version;
export const OF_DEFAULT = data.version;
export const LIST = [...list];
export const NAMESPACE = namespace;
export const HOST = { 'data-version': namespace.version };
export const WRONG_HOST = { 'data-version': version };
export const same = <T>(value: T) => value;
export function returned() {
  return namespace.version;
}
export class Static {
  static version = version;
  static ofNamespace = namespace.version;
}

export { version, version as renamed, default as data } from './data.json';
export * as star from './data.json';
