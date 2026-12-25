/** An export of a module that is spread is what the constant is, not a name of it. */

import { Component, Directive, Input, NgModule } from '@angular/core';
import * as module from './whole_values';
import {
  byName,
  dynamicSchemas,
  listed,
  member,
  short,
  take,
  together,
  wrongSchemas,
} from './whole_objects';

@Directive({ selector: 'a', inputs: [{ ...module }] as any })
export class SpreadModule {
  a!: string;
}

@Directive({ selector: 'a', inputs: take({ x: [{ ...module }] }) })
export class SpreadInArgument {
  a!: string;
}

@Directive({ selector: 'a', inputs: [together] as any })
export class SpreadElsewhere {
  a!: string;
}

@Directive({ selector: 'b', inputs: [module.byShorthand] as any })
export class Shorthand {
  b!: string;
}

/** TypeScript finds no value for an import here. */
@Directive({ selector: 'a', inputs: [short] as any })
export class ShorthandOfImport {
  a!: string;
}

@Directive({ selector: 'a', inputs: [byName] as any })
export class Named {
  a!: string;
}

@Directive({ selector: 'a', inputs: [member] as any })
export class Member {
  a!: string;
}

@Directive({ selector: 'a' })
export class SpreadInDecorator {
  @Input({ ...module } as any) b!: string;
}

@NgModule({ schemas: wrongSchemas, exports: take(listed) })
export class WrongSchemas {}

@NgModule({ exports: own(listed), schemas: wrongSchemas })
export class WrongSchemasAfterFunction {}

@NgModule({ exports: own({ x: 1 }), schemas: wrongSchemas })
export class WrongExports {}

@NgModule({ schemas: dynamicSchemas[0], bootstrap: own(listed) })
export class DynamicSchemas {}

@Component({ template: '', schemas: dynamicSchemas[0], imports: own(listed) })
export class DynamicSchemasOfComponent {}

function own(from: any): any {
  return from.x;
}
