// Default exports without a name, or without a declaration, in the metadata of decorators.
import { Component } from '@angular/core'
import later from './arrow'
import Undecorated from './class'
import Decorated from './decorated'
import Before from './decorated-before'
import made from './function'
import list from './list'

@Component({ selector: 'app-a', template: '', imports: [Undecorated] })
export class ImportsClass {}

@Component({ selector: 'app-b', template: '', imports: [Decorated] })
export class ImportsDirective {}

@Component({ selector: 'app-c', template: '', imports: [Before] })
export class ImportsOtherDirective {}

@Component({ selector: 'app-d', template: '', imports: [made] })
export class ImportsFunction {}

@Component({ selector: 'app-e', template: '', imports: [later] })
export class ImportsArrow {}

@Component({ selector: 'app-f', template: '', imports: [list] })
export class ImportsList {}
