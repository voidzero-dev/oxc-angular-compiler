export interface Entity {
  id: string;
}
export type Kind = 'a' | 'b';
export namespace Shape {
  export interface Box {
    width: number;
  }
}
export function parse(value: string | Entity): Entity | null {
  return typeof value === 'string' ? null : value;
}
export type Parser = typeof parse;
export const SECRET = 'secret';
