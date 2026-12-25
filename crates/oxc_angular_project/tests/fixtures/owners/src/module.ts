import { Component, NgModule } from '@angular/core';
import { PortalModule } from 'lib/portal';
import { WidgetsModule } from 'lib';

@Component({ selector: 'app-in-module', standalone: false, template: `{{ 'a' | portal }}` })
export class Inner {}

@NgModule({ declarations: [Inner], imports: [WidgetsModule, PortalModule], exports: [Inner] })
export class InModule {}
