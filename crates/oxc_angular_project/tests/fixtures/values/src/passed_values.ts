import { optionsOfOther } from './passed_others';

type Transform = (value: any) => unknown;

export function optionsOf(transform: Transform) {
  return { transform };
}
export function named(transform: Transform) {
  return { transform: transform };
}
export function withDefault(transform: Transform = (value: string) => value.length) {
  return { transform };
}
export function again(transform: Transform) {
  return optionsOf(transform);
}
export function inOther(other: { transform: Transform }) {
  return { ...other, alias: 'other' };
}
export const CALLED = optionsOf((value: string) => value.length);
export const CALLED_NAMED = named((value: string) => value.length);
export const CALLED_OTHER = optionsOfOther((value: string) => value.length);
