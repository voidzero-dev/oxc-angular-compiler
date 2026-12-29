import { Component, Directive, NgModule } from '@angular/core';
import { DialogModule } from 'lib/dialog';
import { OverlayModule, PortalModule } from 'lib/portal';

import { InModule } from './module';

/** No component, so nobody asks for a scope. */
@Directive({ selector: '[app-none]' })
export class None {}

/** Its error keeps ngtsc from asking for its scope. */
@Component({ selector: 'app-wrong', imports: [PortalModule, None, 1 as never], template: '' })
export class Wrong {}

/**
 * Another file asked for the portal module before. This is the first that asks for the overlay
 * module, so all others know it by the dialog's module.
 */
@Component({ 
  selector: 'app-dialog',
  imports: [DialogModule],
  template: '<p libPortalOutlet="a" libOverlay="a"></p>',
})
export class Dialog {}

@Component({
  selector: 'app-portal',
  imports: [PortalModule, OverlayModule, InModule],
  template: `<p libPortalOutlet="a" libOverlay="a">{{ 'a' | portal }}</p>`,
})
export class Portal {}

@Component({
  selector: 'app-origin',
  imports: [OverlayModule],
  template: '<p libOverlayOrigin></p>',
})
export class Origin {}

@NgModule({ imports: [PortalModule, Portal], exports: [PortalModule] })
export class App {}
