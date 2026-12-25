import { Component } from '@angular/core';

import { Chart, Loud, Table } from './parts';

@Component({
  selector: 'app-named',
  deferredImports: { first: [Chart], second: [Table, Loud], empty: [] },
  template: `@defer (name first) { <app-chart [data]="1" /> } @defer (name second) { <app-table />{{ 'a' | loud }} }
    @defer (name empty) { <b></b> }`,
})
export class Named {}

/** A block of `deferredImports` that does not exist (11101), in another one. */
@Component({
  selector: 'app-unknown',
  deferredImports: { first: [Chart] },
  template: `@defer (name first) { @defer (name third) { <app-chart /> } }`,
})
export class Unknown {}

/** A block without a name (11100). */
@Component({
  selector: 'app-missing',
  deferredImports: { first: [Chart] },
  template: `@defer { <app-chart /> }`,
})
export class Missing {}
