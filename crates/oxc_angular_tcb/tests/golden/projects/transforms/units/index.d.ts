import { Unit } from './unit';

/** The types of the parameters are declared next to the functions, or in a file behind them. */
export type Length = string | number | null;
export interface Size<T> {
  width: T;
}
export declare class Ratio {
  value: number;
}
export declare function toLength(value: Length): number;
export declare function toSize(value: Size<Length> | Ratio | Date): number;
export declare function toLengths(value: readonly Length[]): number[];
export declare function toUnit(value: Unit): string;
export { toScale, type Unit, type UnitScale } from './unit';
