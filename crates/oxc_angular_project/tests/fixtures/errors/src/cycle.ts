import { forwardRef, NgModule } from '@angular/core';

@NgModule({ imports: [forwardRef(() => Second)], exports: [forwardRef(() => Second)] })
export class First {}
@NgModule({ imports: [First], exports: [First] })
export class Second {}
