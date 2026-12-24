import { Component } from '@angular/core'

import { Table } from './table'

/** Its block is in a copy of this file. */
@Component({
  selector: 'app-copied',
  imports: [Table],
  template: `<b [table]="rows" #all="table">{{ all.table[0].size }}</b>`,
})
class Copied {
  rows = [{ name: '' }]
}
export const component = Copied
