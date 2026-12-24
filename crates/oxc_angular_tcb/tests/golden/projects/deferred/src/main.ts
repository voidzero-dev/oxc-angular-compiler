import { Component } from '@angular/core';

import { Missing, Named, Unknown } from './blocks';
import { Both } from './both';
import { Chart, Table } from './parts';

/** Names without `deferredImports` (11102). */
@Component({
  selector: 'app-unasked',
  imports: [Chart],
  template: `@defer (name first) { <app-chart /> }`,
})
export class Unasked {}

@Component({
  selector: 'app-plain',
  imports: [Chart, Table],
  template: `@defer { <app-chart /> } @placeholder { <app-table /> }`,
})
export class Plain {}

/** One import in both lists (8014). */
@Component({
  selector: 'app-twice',
  imports: [Both],
  deferredImports: { first: [Both] },
  template: `<app-both /> @defer (name first) { <app-both /> }`,
})
export class Twice {}

@Component({
  selector: 'app-main',
  imports: [Named, Unknown, Missing, Unasked, Plain, Twice],
  template: `<app-named /><app-unknown /><app-missing /><app-unasked /><app-plain /><app-twice />`,
})
export class Main {}
