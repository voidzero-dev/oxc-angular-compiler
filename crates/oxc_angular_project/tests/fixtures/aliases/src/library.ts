import { ChangeDetectionStrategy, Directive, Input } from '@angular/core';

@Directive({ selector: '[merged]' })
export class Merged {
  static selector = 'app-merged';
  @Input() merged = 1;
}
export namespace Merged {
  export const extra = 'app-extra';
}

export enum Names {
  First = 'app-first',
  Second = 'app-second',
}

export const OBJECT = { selector: 'app-object' };

/** Not that of the namespace. */
export function suffixed() {
  return 'app-wrong';
}

export namespace ui {
  export const selector = 'app-ui';
  @Directive({ selector: '[inside]' })
  export class Inside {
    static selector = 'app-inside';
    @Input() inside = 1;
  }
  export function suffixed(selector: string) {
    return `${selector}-suffixed`;
  }
  export function prefixed(selector: string) {
    return `prefixed-${selector}`;
  }
  export import Again = Merged;
}

import MergedAgain = Merged;
import NamesAgain = Names;
import uiAgain = ui;
import Inside = uiAgain.Inside;
import OfAlias = uiAgain.Again;
import prefixed = uiAgain.prefixed;
import extra = Merged.extra;
import Strategy = ChangeDetectionStrategy;

export { extra, Inside, MergedAgain, NamesAgain, OfAlias, prefixed, Strategy, uiAgain };
