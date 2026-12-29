import { Directive, NgModule } from '@angular/core'

@Directive({ selector: '[secret]' })
class Secret {}

@Directive({ selector: '[part]' })
export class Part {}

@NgModule({ imports: [Part, Secret], exports: [Part, Secret] })
export class PartsModule {}

export const list = [Part, Secret]
