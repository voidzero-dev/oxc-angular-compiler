/**
 * The files of all projects: as much of the libraries of TypeScript and Angular as these need, so
 * that a version of ngtsc is all that differs, and little has to be checked.
 */
exports['lib.d.ts'] =
  `interface Array<T> { length: number; [index: number]: T; [Symbol.iterator](): Iterator<T>; }
interface ReadonlyArray<T> { readonly length: number; readonly [index: number]: T; }
interface Boolean {}
interface CallableFunction extends Function {}
interface Function { name: string; }
interface IArguments {}
interface NewableFunction extends Function {}
interface Number { toFixed(): string; }
interface Object {}
interface RegExp { test(text: string): boolean; }
interface String { length: number; trim(): string; }
interface TemplateStringsArray extends ReadonlyArray<string> { readonly raw: readonly string[]; }
interface Error { message: string; }
interface IteratorResult<T, TReturn = any> { done?: boolean; value: T; }
interface Iterator<T, TReturn = any, TNext = any> { next(): IteratorResult<T, TReturn>; }
interface Symbol {}
interface SymbolConstructor { readonly iterator: unique symbol; }
declare const Symbol: SymbolConstructor;
interface Promise<T> { then(done: (value: T) => void): void; }
interface Iterable<T, TReturn = any, TNext = any> { [Symbol.iterator](): Iterator<T, TReturn, TNext>; }
type Partial<T> = { [P in keyof T]?: T[P] };
type NonNullable<T> = T & {};

interface EventTarget { dispatchEvent(event: Event): boolean; }
interface Event { type: string; target: EventTarget | null; }
interface MouseEvent extends Event { clientX: number; }
interface AnimationEvent extends Event { animationName: string; }
interface HTMLElementEventMap { click: MouseEvent; load: Event; animationend: AnimationEvent; }
interface HTMLElement extends EventTarget {
  title: string;
  addEventListener<K extends keyof HTMLElementEventMap>(
    type: K, listener: (this: HTMLElement, event: HTMLElementEventMap[K]) => any): void;
  addEventListener(type: string, listener: (event: Event) => any): void;
}
interface HTMLInputElement extends HTMLElement { value: string; checked: boolean; }
interface HTMLImageElement extends HTMLElement { src: string; width: number; }
interface HTMLElementTagNameMap {
  button: HTMLElement; div: HTMLElement; img: HTMLImageElement; input: HTMLInputElement;
}
interface Document {
  createElement<K extends keyof HTMLElementTagNameMap>(tag: K): HTMLElementTagNameMap[K];
  createElement(tag: string): HTMLElement;
}
interface Window {
  addEventListener(type: string, listener: (event: Event) => any): void;
}
declare const document: Document;
declare const window: Window;
declare namespace Intl { interface NumberFormatOptions {} }
`

const CORE = `export declare const ɵINPUT_SIGNAL_BRAND_WRITE_TYPE: unique symbol;
export declare const ɵINPUT_SIGNAL_BRAND_READ_TYPE: unique symbol;
export declare const ɵWRITABLE_SIGNAL: unique symbol;
export declare const SIGNAL: unique symbol;

export interface Component {
  selector?: string; template?: string; templateUrl?: string; standalone?: boolean;
  imports?: any[]; deferredImports?: any; schemas?: any[]; host?: any; hostDirectives?: any[];
  inputs?: any[]; outputs?: any[]; exportAs?: string; styles?: any; preserveWhitespaces?: boolean;
  providers?: any[]; styleUrls?: string[];
}
export declare const Component: (options: Component) => (type: any) => any;
export declare const Directive: (options?: Component) => (type: any) => any;
export declare const Pipe: (options: any) => (type: any) => any;
export declare const NgModule: (options?: any) => (type: any) => any;
export declare const Injectable: (options?: any) => (type: any) => any;
export declare const Input: (options?: any) => any;
export declare const Output: (alias?: string) => any;
export declare const HostBinding: (name?: string) => any;
export declare const HostListener: (name: string, args?: string[]) => any;
export declare const CUSTOM_ELEMENTS_SCHEMA: any;
export declare const NO_ERRORS_SCHEMA: any;

export type Signal<T> = (() => T) & { [SIGNAL]: unknown };
export interface WritableSignal<T> extends Signal<T> {
  [ɵWRITABLE_SIGNAL]: T; set(value: T): void; asReadonly(): Signal<T>;
}
export declare function signal<T>(value: T): WritableSignal<T>;
export type ɵUnwrapSignal<T> = T extends Signal<infer V> ? V : T;
export declare function ɵunwrapWritableSignal<T>(value: T | { [ɵWRITABLE_SIGNAL]: T }): T;
export interface InputSignalWithTransform<T, TransformT> extends Signal<T> {
  [ɵINPUT_SIGNAL_BRAND_READ_TYPE]: T; [ɵINPUT_SIGNAL_BRAND_WRITE_TYPE]: TransformT;
}
export interface InputSignal<T> extends InputSignalWithTransform<T, T> {}
export interface InputFunction { <T>(value: T): InputSignal<T>; required<T>(): InputSignal<T>; }
export declare const input: InputFunction;
export type ɵUnwrapInputSignalWriteType<Field> =
  Field extends InputSignalWithTransform<any, infer WriteT> ? WriteT : never;
export type ɵUnwrapDirectiveSignalInputs<Dir, Fields extends keyof Dir> = {
  [P in Fields]: ɵUnwrapInputSignalWriteType<Dir[P]>;
};
export declare function ɵassertType<T>(value: unknown): asserts value is T;

export interface OutputRef<T> { subscribe(callback: (value: T) => void): void; }
export declare class EventEmitter<T> implements OutputRef<T> {
  emit(value?: T): void; subscribe(callback: (value: T) => void): void;
}
export declare class ElementRef<T = any> { nativeElement: T; }
export declare abstract class TemplateRef<C> { __context: C; }
export declare class ViewContainerRef { clear(): void; }
export interface PipeTransform { transform(value: any, ...args: any[]): any; }
export interface TrackByFunction<T> { <U extends T>(index: number, item: T & U): any; }
export interface AnimationCallbackEvent { target: HTMLElement; animationComplete: Function; }

export declare type ɵɵComponentDeclaration<
  T, S, E, I, O, Q, C = never, L = false, H = never, N = false> = unknown;
export declare type ɵɵDirectiveDeclaration<
  T, S, E, I, O, Q, C = never, L = false, H = never, N = false> = unknown;
export declare type ɵɵPipeDeclaration<T, N, L = false> = unknown;
export declare type ɵɵNgModuleDeclaration<T, D, I, E> = unknown;
export declare type ɵɵFactoryDeclaration<T, C> = unknown;
`
exports['node_modules/@angular/core/index.d.ts'] = CORE
exports['node_modules/@angular/core/package.json'] =
  '{"name": "@angular/core", "version": "0.0.0-VERSION", "types": "index.d.ts"}'

exports['node_modules/@angular/common/index.d.ts'] = `import * as i0 from '@angular/core';
export declare class NgIf<T = unknown> {
  ngIf: T; ngIfElse: i0.TemplateRef<any> | null;
  static ngTemplateGuard_ngIf: 'binding';
  static ngTemplateContextGuard<T>(dir: NgIf<T>, ctx: any): ctx is { $implicit: T; ngIf: T };
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgIf<any>, "[ngIf]", never, { "ngIf": { "alias": "ngIf"; "required": false; }; "ngIfElse": { "alias": "ngIfElse"; "required": false; }; }, {}, never, never, true, never>;
}
export declare class NgForOf<T> {
  ngForOf: T[]; ngForTrackBy: any;
  static ngTemplateContextGuard<T>(dir: NgForOf<T>, ctx: any): ctx is { $implicit: T; index: number };
  static ɵdir: i0.ɵɵDirectiveDeclaration<NgForOf<any>, "[ngFor][ngForOf]", never, { "ngForOf": { "alias": "ngForOf"; "required": false; }; "ngForTrackBy": { "alias": "ngForTrackBy"; "required": false; }; }, {}, never, never, true, never>;
}
`
exports['node_modules/@angular/forms/index.d.ts'] = ''
exports['node_modules/@angular/forms/signals.d.ts'] = `import * as i0 from '@angular/core';
export interface FieldState<T> { value: i0.WritableSignal<T>; }
export type FieldTree<T> = () => FieldState<T>;
export declare class FormField<T> {
  readonly formField: i0.InputSignal<FieldTree<T>>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<FormField<any>, "[formField]", never, { "formField": { "alias": "formField"; "required": true; "isSignal": true; }; }, {}, never, never, true, never>;
}
export declare class Field<T> {
  readonly field: i0.InputSignal<FieldTree<T>>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Field<any>, "[field]", never, { "field": { "alias": "field"; "required": true; "isSignal": true; }; }, {}, never, never, true, never>;
}
`
exports['node_modules/@angular/forms/package.json'] =
  '{"name": "@angular/forms", "version": "0.0.0-VERSION", "exports": {"./signals": {"types": "./signals.d.ts"}}}'
exports['node_modules/@angular/common/package.json'] =
  '{"name": "@angular/common", "version": "0.0.0-VERSION", "types": "index.d.ts"}'
