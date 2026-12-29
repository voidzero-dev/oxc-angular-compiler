import { Directive, NgModule } from '@angular/core'

@Directive({ selector: '[other]' })
class Other {}

// The entry point does not have it.
@NgModule({ imports: [Other], exports: [Other] })
export class OtherModule {}
