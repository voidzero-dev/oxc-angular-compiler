import { Directive, Input } from '@angular/core'

export interface Columns<S> {
  names: S[]
}

/** ngtsc writes the type constructor into this file, as it cannot name a global in another one. */
@Directive({ selector: '[table]', exportAs: 'table' })
export class Table<T = unknown, S extends string = never, F = Record<string, unknown>> {
  @Input() table!: T[]
  @Input() columns?: Columns<S>
  @Input() filters?: F
}

@Directive({ selector: '[anchor]', exportAs: 'anchor' })
export class Anchor<E extends HTMLElement> {
  @Input() anchor!: E
}

interface Hidden {
  secret: string
}

/** Nor can the check file name this one. */
@Directive({ selector: '[hides]', exportAs: 'hides' })
export class Hides<T extends Hidden> {
  @Input() hides!: T
}
