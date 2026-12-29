export interface Unit {
  name: string;
}
export type Scale = 'small' | 'large';
export declare function toScale(value: Scale | Unit): number;
export { Scale as UnitScale };
