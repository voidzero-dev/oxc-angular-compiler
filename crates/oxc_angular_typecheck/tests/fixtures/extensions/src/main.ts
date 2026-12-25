import { Component } from '@angular/core';

import { InScript } from './directive';
import { InModule, NextToComponent } from './module.mjs';
import { OnlyDirective } from './only_directive.mjs';
import { Script, ScriptPipe, WrongSelector } from './script';

@Component({
  selector: 'app-main',
  template: `
    <app-script [value]="1" [missing]="1" #script /> {{ script.missing }}
    <app-module [value]="1" [missing]="1" #module /> {{ module.missing }}
    <p [next]="1" [other]="'a'"></p>
    {{ (1 | script).missing }}
    <p directive="a" only="a"></p>
    {{ missing }}
  `,
  imports: [InModule, InScript, NextToComponent, OnlyDirective, Script, ScriptPipe],
})
export class Main {}

@Component({ template: '', imports: [WrongSelector] })
export class ImportsWrong {}
