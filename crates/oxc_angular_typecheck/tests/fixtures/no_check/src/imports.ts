// @ts-nocheck
import { Component } from '@angular/core'

import { SHARED } from './shared'

const wrong: string = 1

// The block needs an import of the directive, and the comment is not before that.
@Component({ selector: 'app-inside', template: '<i [shared]="1">{{ missing }}</i>', imports: [SHARED] })
class Inside {}
