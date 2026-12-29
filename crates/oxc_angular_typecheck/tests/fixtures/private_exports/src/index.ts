import { Directive, NgModule } from '@angular/core'

import { HiddenModule } from './hidden'
import { Renamed } from './renamed'

export * from './parts'
export { Renamed as Public } from './renamed'

@Directive({ selector: '[own]' })
class Own {}

@Directive({ selector: '[host]', hostDirectives: [Own, Renamed] })
export class Host {}

@Directive({ selector: '[internal]' })
class Internal {}

// Nobody can import it, so nobody sees what it exports.
@NgModule({ imports: [Internal], exports: [Internal] })
class InternalModule {}

@NgModule({ imports: [InternalModule, HiddenModule, Own], exports: [Own, HiddenModule, Host, Renamed] })
export class PublicModule {}
