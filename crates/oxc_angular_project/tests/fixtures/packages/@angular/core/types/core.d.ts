/** What the fixtures use of `@angular/core`, declared the way its package does. */
import { ModelOptions, ɵINPUT_SIGNAL_BRAND_WRITE_TYPE } from './_signals-chunk';
export { ɵINPUT_SIGNAL_BRAND_WRITE_TYPE } from './_signals-chunk';

type Signal<T> = (() => T) & { readonly brand: unique symbol };
interface WritableSignal<T> extends Signal<T> {
  set(value: T): void;
}
interface InputOptions<T, TransformT> {
  alias?: string;
  transform?: (value: TransformT) => T;
}
interface InputSignalWithTransform<T, TransformT> extends Signal<T> {
  [ɵINPUT_SIGNAL_BRAND_WRITE_TYPE]: TransformT;
}
interface InputSignal<T> extends InputSignalWithTransform<T, T> {}
interface InputFunction {
  <T>(): InputSignal<T | undefined>;
  <T>(initialValue: T, options?: { alias?: string }): InputSignal<T>;
  <T, TransformT>(
    initialValue: T,
    options: InputOptions<T, TransformT>,
  ): InputSignalWithTransform<T, TransformT>;
  required: {
    <T>(options?: { alias?: string }): InputSignal<T>;
    <T, TransformT>(options: InputOptions<T, TransformT>): InputSignalWithTransform<T, TransformT>;
  };
}
declare const input: InputFunction;
interface ModelSignal<T> extends WritableSignal<T> {}
interface ModelFunction {
  <T>(): ModelSignal<T | undefined>;
  <T>(initialValue: T, options?: ModelOptions): ModelSignal<T>;
  required<T>(options?: ModelOptions): ModelSignal<T>;
}
declare const model: ModelFunction;
declare class OutputEmitterRef<T> {
  emit(value: T): void;
  subscribe(callback: (value: T) => void): void;
}
declare function output<T = void>(options?: { alias?: string }): OutputEmitterRef<T>;
declare function viewChild<T>(locator: unknown): Signal<T | undefined>;
declare function contentChildren<T>(locator: unknown): Signal<readonly T[]>;
declare function inject<T>(token: unknown): T;

declare class EventEmitter<T> {
  emit(value?: T): void;
  subscribe(next?: (value: T) => void): void;
}
declare class ElementRef<T = any> {
  nativeElement: T;
}
declare abstract class TemplateRef<C> {
  abstract readonly elementRef: ElementRef;
}
declare abstract class ViewContainerRef {
  abstract clear(): void;
}
declare class QueryList<T> {
  readonly first: T;
}
interface PipeTransform {
  transform(value: any, ...args: any[]): any;
}
interface Type<T> extends Function {
  new (...args: any[]): T;
}
interface ModuleWithProviders<T> {
  ngModule: Type<T>;
  providers?: unknown[];
}
interface SchemaMetadata {
  name: string;
}
declare const CUSTOM_ELEMENTS_SCHEMA: SchemaMetadata;
declare const NO_ERRORS_SCHEMA: SchemaMetadata;
type NgIterable<T> = Array<T> | Iterable<T>;

declare const Component: (metadata: object) => ClassDecorator;
declare const Directive: (metadata?: object) => ClassDecorator;
declare const Pipe: (metadata: object) => ClassDecorator;
declare const NgModule: (metadata?: object) => ClassDecorator;
declare const Injectable: (metadata?: object) => ClassDecorator;
declare const Input: (options?: string | object) => PropertyDecorator;
declare const Output: (alias?: string) => PropertyDecorator;
declare const HostBinding: (name?: string) => PropertyDecorator;
declare const HostListener: (name: string, args?: string[]) => MethodDecorator;
declare const ViewChild: (selector: unknown, options?: object) => PropertyDecorator;
declare const ContentChildren: (selector: unknown, options?: object) => PropertyDecorator;
declare function forwardRef(fn: () => unknown): Type<any>;
declare function booleanAttribute(value: unknown): boolean;
declare function numberAttribute(value: unknown, fallback?: number): number;

type ɵɵDirectiveDeclaration<
  T,
  Selector extends string,
  ExportAs extends string[],
  InputMap,
  OutputMap,
  QueryFields extends string[],
  NgContentSelectors = never,
  IsStandalone = false,
  HostDirectives = never,
  IsSignal = false,
> = unknown;
type ɵɵComponentDeclaration<
  T,
  Selector extends string,
  ExportAs extends string[],
  InputMap,
  OutputMap,
  QueryFields extends string[],
  NgContentSelectors extends string[],
  IsStandalone = false,
  HostDirectives = never,
  IsSignal = false,
> = unknown;
type ɵɵPipeDeclaration<T, Name extends string, IsStandalone = false> = unknown;
type ɵɵNgModuleDeclaration<T, Declarations, Imports, Exports> = unknown;
type ɵɵInjectorDeclaration<T> = unknown;
type ɵɵInjectableDeclaration<T> = unknown;
type ɵɵFactoryDeclaration<T, CtorDependencies> = unknown;
type ɵUnwrapDirectiveSignalInputs<Dir, Fields extends keyof Dir> = Pick<Dir, Fields>;
declare const ɵNgFieldDirective: unique symbol;
declare enum ChangeDetectionStrategy {
  OnPush = 0,
  Default = 1,
}
declare enum ViewEncapsulation {
  Emulated = 0,
  None = 2,
  ShadowDom = 3,
}

export { CUSTOM_ELEMENTS_SCHEMA, ChangeDetectionStrategy, Component, ContentChildren, Directive, ElementRef, EventEmitter, HostBinding, HostListener, Injectable, Input, NO_ERRORS_SCHEMA, NgModule, Output, OutputEmitterRef, Pipe, QueryList, TemplateRef, ViewChild, ViewContainerRef, ViewEncapsulation, booleanAttribute, contentChildren, forwardRef, inject, input, model, numberAttribute, output, viewChild, ɵNgFieldDirective };
export type { InputSignal, InputSignalWithTransform, ModelOptions, ModelSignal, ModuleWithProviders, NgIterable, PipeTransform, SchemaMetadata, Signal, Type, WritableSignal, ɵUnwrapDirectiveSignalInputs, ɵɵComponentDeclaration, ɵɵDirectiveDeclaration, ɵɵFactoryDeclaration, ɵɵInjectableDeclaration, ɵɵInjectorDeclaration, ɵɵNgModuleDeclaration, ɵɵPipeDeclaration };
