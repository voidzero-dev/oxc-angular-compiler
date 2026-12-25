import { NgModule } from '@angular/core';

import { SecondModule } from './second';

/** Finds the cycle while the scope of `SecondModule` is made. The error is in the other file. */
@NgModule({ exports: [SecondModule] })
export class FirstModule {}
