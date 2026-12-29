import { Component, input, signal } from '@angular/core'

@Component({ selector: 'app-user', template: `<b>{{ name().length }}</b>` })
export class User {
  readonly name = input.required<string>()
}

@Component({ selector: 'app-root', imports: [User], templateUrl: './app.html' })
export class App {
  readonly user = signal('Ada')
  readonly count = 1
}
