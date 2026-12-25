export interface Shown {
  text: string
}

interface Hidden {
  text: string
}

class HiddenClass {
  text = ''
}

export function fromShown(value: Shown): string {
  return value.text
}

export function fromHidden(value: Hidden): string {
  return value.text
}

export function fromHiddenClass(value: Shown | HiddenClass | undefined): string {
  return value?.text ?? ''
}

export function fromHiddenArgument(value: ReadonlyArray<Hidden>): string {
  return value.map((it) => it.text).join()
}

export function generic<T extends Shown>(value: T): string {
  return value.text
}

export function overloaded(value: string): string
export function overloaded(value: number): string
export function overloaded(value: string | number): string {
  return String(value)
}

export function rest(...values: string[]): string {
  return values.join()
}

// @ts-ignore It has no type.
export function untyped(value): string {
  return String(value)
}

export function nothing(): string {
  return ''
}

export const arrow = (value: Shown): string => value.text

export const alias = fromShown

export const text = 'text'

export class Tools {
  static read(value: Shown): string {
    return value.text
  }
}
