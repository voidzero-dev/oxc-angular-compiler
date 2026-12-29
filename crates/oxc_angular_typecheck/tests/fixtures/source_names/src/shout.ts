import { Pipe } from '@angular/core'

@Pipe({ name: 'shout' })
export class Shout {
  transform(text: string): string {
    return text.toUpperCase()
  }
}
