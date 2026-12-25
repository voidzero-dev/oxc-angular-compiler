import { NgClass } from '@angular/common';
import { Component, Directive } from '@angular/core';

@Component({
  selector: 'app-card',
  template: '<ng-content select="[cardTitle]" /><ng-content /><ng-content select="footer" />',
})
export class Card {}

@Directive({ selector: '[cardTitle]' })
export class CardTitle {}

/** The usual way to export what belongs together. */
export const CARD_PARTS = [Card, CardTitle, [NgClass]] as const;
