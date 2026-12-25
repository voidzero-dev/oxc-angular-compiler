import { DatePipe } from '@angular/common';
import { Component } from '@angular/core';

import { Bold, Button as Push, Upper } from './parts';
import * as all from './parts';

const Alias = Push;

/** The names of the file are the scope. */
@Component({
  template: `<Push [label]="'a' | Upper" @Bold(weight="700") #b /><Local />{{ 1 | DatePipe }}<Alias />`,
})
export class User {}

@Component({ template: '' })
export class Local {}
