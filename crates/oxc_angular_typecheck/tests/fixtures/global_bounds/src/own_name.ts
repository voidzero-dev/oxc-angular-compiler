import { Component } from '@angular/core'

import { Anchor } from './table'

interface HTMLElement {
  other: number
}

/** A global has another meaning in this file. */
@Component({
  selector: 'app-own-name',
  imports: [Anchor],
  template: `<i [anchor]="button" #a="anchor">{{ a.anchor.disabled }}</i>`,
})
class OwnName {
  button!: HTMLButtonElement
  own!: HTMLElement
}
export const component = OwnName
