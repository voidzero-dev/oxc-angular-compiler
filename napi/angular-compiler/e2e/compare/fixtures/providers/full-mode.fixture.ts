/**
 * Injectables, pipes, directives and NgModules as an application build compiles them. Without
 * `ngtscMode` a file with no component is compared with ngtsc's local compilation mode, which
 * reads dependencies and scopes in another way.
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    type: 'full-transform',
    name: 'full-mode-injectables',
    category: 'providers',
    description: 'Injectable forms and constructor dependencies in full compilation mode',
    className: 'RootService',
    ngtscMode: 'full',
    sourceCode: `
import { Inject, Injectable, InjectionToken, Optional, SkipSelf } from '@angular/core';

export const TOKEN = new InjectionToken<string>('TOKEN');

@Injectable()
export class PlainService {}

@Injectable({ providedIn: 'root' })
export class RootService {
  constructor(
    private plain: PlainService,
    @Inject(TOKEN) private token: string,
    @Optional() @SkipSelf() private parent: RootService | null,
  ) {}
}

@Injectable({ providedIn: 'any', useFactory: (plain: PlainService) => plain, deps: [PlainService] })
export class FactoryService {}

@Injectable({ providedIn: 'root', useExisting: RootService })
export class ExistingService {}
    `.trim(),
    expectedFeatures: ['ɵɵdefineInjectable'],
  },
  {
    type: 'full-transform',
    name: 'full-mode-declarations',
    category: 'providers',
    description: 'A directive, a pipe and their NgModule in full compilation mode',
    className: 'HighlightDirective',
    ngtscMode: 'full',
    sourceCode: `
import { Directive, Injectable, Input, NgModule, Pipe } from '@angular/core';

@Injectable()
export class Colors {}

@Directive({ selector: '[highlight]', standalone: false })
export class HighlightDirective {
  @Input() highlight = '';
  constructor(private colors: Colors) {}
}

@Pipe({ name: 'shout', standalone: false, pure: false })
export class ShoutPipe {
  constructor(private colors: Colors) {}
  transform(value: string) {
    return value.toUpperCase();
  }
}

@NgModule({
  declarations: [HighlightDirective, ShoutPipe],
  exports: [HighlightDirective, ShoutPipe],
  providers: [Colors],
})
export class HighlightModule {}
    `.trim(),
    expectedFeatures: ['ɵɵdefineDirective', 'ɵɵdefinePipe', 'ɵɵdefineNgModule'],
  },
]
