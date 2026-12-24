export interface Shape {
  name: string;
}
export type Alias = { name: string } | Service;
export class Service {}
export abstract class Base {}
/** A type and a value of the same name. */
export interface Both {}
export const Both = class {};
export interface Merged {}
export class Merged {}
export enum Kind {
  One,
}
export namespace Space {
  export class Inner {}
  export interface Hidden {}
}
export default interface Standard {}
/** Classes without a decorator that a directive can extend. */
export class NeedsService {
  constructor(service: Service);
  constructor(readonly service: Service) {}
}
export class Overloads {
  constructor(service: Service);
  constructor() {}
}
export class Between extends NeedsService {}
