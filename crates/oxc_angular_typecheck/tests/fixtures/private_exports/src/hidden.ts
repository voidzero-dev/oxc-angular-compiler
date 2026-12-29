import { Component, Directive, NgModule, Pipe } from '@angular/core'

@Pipe({ name: 'hidden' })
export class HiddenPipe {
  transform(value: string): string {
    return value
  }
}

@Directive({ selector: '[deep]' })
export class Deep {}

@Component({ selector: 'app-hidden', template: '{{ missing }}', hostDirectives: [Deep] })
export class Hidden {}

@NgModule({
  declarations: [HiddenPipe],
  imports: [Hidden],
  exports: [[HiddenPipe], Hidden, HiddenPipe],
})
export class HiddenModule {}
