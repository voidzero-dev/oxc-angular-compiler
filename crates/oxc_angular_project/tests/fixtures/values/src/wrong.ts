import { One } from './classes';
import { names } from './names';

declare function load(): string;

export const broken = load() + '-x';
export function body() {
  const name = 'x';
  return name;
}
export const later = { get name() { return 'x'; } };
export function unpacked({ name }: { name: string }) {
  return name;
}
export namespace Space {
  export const NAME = 'space';
}
export const [{ x: Destructured }] = [{ x: broken }];
export const { main, ...others } = names;
export let UNTYPED: any;
export const nested = { deep: { key: UNTYPED ? 'a' : load() } };
export const LIST = [One, names.main, undefined] as any[];
export const spread = [...(LIST as any), ...names.main] as any;
export const modules = [One] as any;
