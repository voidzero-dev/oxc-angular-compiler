import { Component } from '@angular/core'

import { Shout } from './shout'
import { through } from './through'

export const pipes = [Shout]

// The pipe is known by the module of the list, which does not export it. This file has a name for it.
@Component({ selector: 'app-loud', template: '{{ 1 | shout }}', imports: through })
export class Loud {}

@Component({ selector: 'app-other', template: '{{ missing }}' })
export class Other {}
