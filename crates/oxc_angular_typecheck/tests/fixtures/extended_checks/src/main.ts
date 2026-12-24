// Extended checks, of which Angular has not the same in each version.
import { Component, input, signal } from '@angular/core'

interface User {
  id: number
  name: string
  address?: { city: string }
}

@Component({
  selector: 'app-checks',
  template: `
    {{ user.name ?? 'nobody' }} {{ user.address ?? 'nowhere' }}
    {{ user?.name }} {{ user.address?.city }}
    {{ label }} {{ label() }} {{ count }}
    @for (user of users; track byId) {
      {{ user.name }}
    }
    <p ([title])="user.name" [style.width]="3" (click)="save"></p>
    <p [title.px]="user.name" attr.x="1">{{ (user.address ?? null) && enabled || label() }}</p>
    @let unused = 1;
  `,
})
export class Checks {
  user: User = { id: 1, name: '' }
  users: User[] = []
  enabled = true
  readonly count = signal(0)

  label(): string {
    return ''
  }

  byId(_index: number, user: User): number {
    return user.id
  }

  save(): void {}
}

// What is passed to an arrow function has a place since 22.3.
@Component({
  selector: 'app-arrow',
  template: '<p [title]="users().map((user) => user.nme).join()" (click)="add((user) => user)"></p>',
})
export class Arrow {
  readonly users = input<User[]>([])

  add(_create: () => User): void {}
}
