import { Component, Directive, Input, ModuleWithProviders, NgModule, Pipe } from '@angular/core';

@Component({ selector: 'app-shared', standalone: false, template: '<i inner></i>' })
export class Shared {
  @Input({ required: true }) value!: number;
}

@Pipe({ name: 'shared', standalone: false })
export class SharedPipe {
  transform(value: number): number {
    return value;
  }
}

/** Declared, but not exported. */
@Directive({ selector: '[inner]', standalone: false })
export class Inner {}

@NgModule({ declarations: [Shared, SharedPipe, Inner], exports: [Shared, SharedPipe] })
export class SharedModule {
  static forRoot(): ModuleWithProviders<SharedModule> {
    return { ngModule: SharedModule, providers: [] };
  }
}

export function provideShared(): ModuleWithProviders<SharedModule> {
  return SharedModule.forRoot();
}
