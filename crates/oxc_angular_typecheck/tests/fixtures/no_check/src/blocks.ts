// @ts-nocheck
import { Component } from '@angular/core'

const wrong: string = 1

// Nobody can import it, so its block has to be in this file, where TypeScript checks nothing.
@Component({ selector: 'app-inside', template: '{{ missing }}<whatever></whatever>' })
class Inside {}

// Its block has a file of its own.
@Component({ selector: 'app-outside', template: '{{ missing }}' })
export class Outside {}
