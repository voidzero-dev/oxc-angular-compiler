/**
 * @Service compilation fixtures (Angular 22+).
 */
import type { Fixture } from '../types.js'

export const fixtures: Fixture[] = [
  {
    type: 'full-transform',
    name: 'service-forms',
    category: 'services',
    description: 'A service without a config, with a custom factory and not provided automatically',
    className: 'PlainService',
    sourceCode: `
import { Service, inject } from '@angular/core';

@Service()
export class PlainService {}

@Service({ autoProvided: false })
export class ManualService {}

@Service({ factory: () => new FactoryService() })
export class FactoryService {
  readonly plain = inject(PlainService);
}

const factory = () => new ShorthandService();

@Service({ factory, autoProvided: true })
export class ShorthandService {}
    `.trim(),
    expectedFeatures: ['ɵɵdefineService'],
  },
  {
    type: 'full-transform',
    name: 'service-member-decorators',
    category: 'services',
    description: 'Angular member decorators are removed from a service class',
    className: 'HostService',
    sourceCode: `
import { HostListener, Input, Service } from '@angular/core';

@Service()
export class HostService {
  @Input() value = 1;
  @HostListener('click') onClick() {}
}
    `.trim(),
    expectedFeatures: ['ɵɵdefineService'],
  },
]
