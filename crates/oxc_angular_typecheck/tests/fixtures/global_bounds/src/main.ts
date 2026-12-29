import { Component } from '@angular/core'

import { Anchor, Columns, Hides, Table } from './table'

@Component({
  selector: 'app-main',
  imports: [Table, Anchor, Hides],
  template: `
    <b [table]="rows" #all="table">{{ all.table[0].size }} {{ all.filters?.['a'] }}</b>
    <b [table]="rows" [columns]="columns" #some="table">{{ takes(some) }} {{ takes(all) }}</b>
    <i [anchor]="button" #a="anchor">{{ a.anchor.disabled }} {{ a.anchor.missing }}</i>
    <i [anchor]="'text'"></i>
    <u [hides]="hidden" #h="hides">{{ h.hides.secret }}</u>
  `,
})
export class Main {
  rows = [{ name: '' }]
  columns: Columns<'name' | 'size'> = { names: ['name'] }
  button!: HTMLButtonElement
  hidden = { secret: '' }
  takes(table: Table<{ name: string }, 'name' | 'size'>) {
    return table.columns?.names.length
  }
}
