import { CommonModule } from '@angular/common';
import {
  ChangeDetectionStrategy,
  CUSTOM_ELEMENTS_SCHEMA,
  Directive,
  forwardRef,
  Input,
  NO_ERRORS_SCHEMA,
  Pipe,
  ViewEncapsulation,
} from '@angular/core';
import { LibModule } from 'lib';

import { list } from './functions';

@Directive({ selector: '[one]' })
export class One {
  @Input() one: unknown;
}
@Directive({ selector: '[two]' })
export class Two {
  @Input() two: unknown;
}
@Pipe({ name: 'three' })
export class Three {
  transform(value: string) {
    return value;
  }
}
export const COMMON = [CommonModule];
export const LIBRARY = [LibModule] as const;
export const DIRECTIVES = [One, [Two]];
export const PIPES = list(Three);
export const ALL = [...COMMON, ...DIRECTIVES, PIPES];
export const LATER = [forwardRef(() => Later)];
export const SCHEMAS = [CUSTOM_ELEMENTS_SCHEMA];
export const SCHEMA = NO_ERRORS_SCHEMA;
export const options = {
  changeDetection: ChangeDetectionStrategy.OnPush,
  encapsulation: ViewEncapsulation.None,
  preserveWhitespaces: true,
};
export const HOSTS = [{ directive: One, inputs: ['one: first'] }];
export default class Default {
  static readonly imports = [One];
}

@Directive({ selector: '[later]' })
export class Later {}
