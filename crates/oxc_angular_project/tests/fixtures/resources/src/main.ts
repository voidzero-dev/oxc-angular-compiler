import { Component, Directive, HostBinding, HostListener, Input, Pipe } from '@angular/core';
import * as core from '@angular/core';
import { ANIMATED, EVENT, STYLES, TEMPLATE, URL } from './texts';

const CLASSES = 'a b';
const FLAG = 'both';

/** Bindings of the host: what is a string, a name or something else. */
@Directive({
  selector: '[appHost]',
  host: {
    'class': 'fixed',
    [`[title]`]: 'name',
    '[id]': `name`,
    "(click)": 'pressed($event, "é", \'x\')',
    role: 'button',
    'tabindex': '' + 0,
    '[class.on]': FLAG,
    '(keydown.enter)': ('name'),
  },
})
export class Host {
  name = 'ü';
  @HostBinding() title = '';
  @HostBinding('attr.a\u{62}c') @HostBinding('class.on') both = true;
  @HostBinding(`style.color`) get color() {
    return 'red';
  }
  @core.HostBinding('hidden') set hidden(value: boolean) {}
  @HostBinding('attr.q') 'quoted' = 1;
  @HostListener('click') plain() {}
  @HostListener('click', ['$event', '$event.target', `1`, "a"])
  @HostListener('window:resize', [])
  pressed(...values: unknown[]) {}
  @HostListener(EVENT) computed() {}
}

/** Nothing is bound. */
@Directive({ selector: '[appBare]', host: {} })
export class Bare {
  @Input() value = 1;
}

/* 😀 The offsets are in UTF-16. */
@Component({ selector: 'app-inline', template: '<p>{{ \'a\' }}</p>', styles: 'p { color: red }' })
export class Inline {}

@Component({
  selector: 'app-literal',
  template: `
    <p>{{ name }}</p>`,
  styles: [`p { color: "é" }`, 'b {}', ...STYLES, CLASSES + ' {}'],
})
export class Literal {
  name = '';
}

@Component({ selector: 'app-indirect', template: TEMPLATE, styles: STYLES })
export class Indirect {
  name = '';
}

@Component({ selector: 'app-joined', template: ('<p>' + '</p>'), styleUrls: ['./a.css', ...['./b.css']] })
export class Joined {}

@Component({ selector: 'app-parenthesized', template: (`<p></p>`), styleUrl: './a.css' })
export class Parenthesized {}

@Component({ selector: 'app-external', templateUrl: './panel.html', template: 'unused' })
export class External {
  title = '';
}

@Component({ selector: 'app-external-value', templateUrl: URL, styles: [] })
export class ExternalValue {
  title = '';
}

/** Classes that are not at the top level. */
export function make() {
  const TEXT = '<i></i>';
  @Component({ selector: 'app-nested', template: TEXT, host: { '[title]': 'title' } })
  class Nested {
    title = '';
    @HostListener('focus', ['$event']) focused(event: unknown) {}
  }
  return Nested;
}

/** Errors that the file alone decides, or with the files that it names. */
@Component({ selector: 'app-animated-file', animations: [], templateUrl: './animated.html' })
export class AnimationsConflictInFile {}
@Component({ selector: 'app-animated-value', animations: [1], template: ANIMATED })
export class AnimationsConflictInValue {}
@Component({ selector: 'app-animated-only', templateUrl: './animated.html' })
export class AnimationsOnly {}
@Directive({ selector: '[appParser]', host: { '[title]': 'a b' } })
export class HostParserError {}
@Component({
  selector: 'app-animations',
  animations: [],
  template: '<p animate.enter="shown"></p>',
})
export class AnimationsConflict {}
@Component({ selector: 'app-animated', animations: [], template: '<p [animate.leave]="x">{{' })
export class AnimationsConflictInBinding {
  x = '';
}
@Component({ selector: 'app-no-template' })
export class NoTemplate {}
@Component({ selector: 'app-url', templateUrl: 1 as any })
export class WrongUrl {}
@Component({ selector: 'app-value', template: Math.random() as any })
export class WrongTemplate {}
@Component({ selector: 'app-two', template: '', styleUrl: './a.css', styleUrls: ['./b.css'] })
export class TwoStyleUrls {}
@Component({ selector: 'app-old', standalone: false, imports: [Host], schemas: [], template: '' })
export class Old {}
@Component({ selector: 'app-schemas', schemas: ['any'] as any, template: '' })
export class WrongSchemas {}
@Component({ selector: 'app-missing', templateUrl: './missing.html' })
export class MissingTemplate {}
@Component({ selector: 'app-missing-style', template: '', styleUrls: ['./missing.css'] })
export class MissingStyle {}
@Directive({ selector: '' })
export class EmptySelector {}
@Directive({ selector: 1 as any })
export class WrongSelector {}
@Directive({ selector: '[appInputs]', inputs: [1] as any })
export class WrongInputs {}
@Directive({ selector: '[appListener]' })
export class WrongListener {
  @HostListener(1 as any) listen() {}
}
@Directive({ selector: '[appHostValue]', host: { '[a]': 1 } as any })
export class WrongHost {}
@Directive({ selector: '[appHostNumber]', host: { a: 1 as any } })
export class WrongHostValue {}
@Pipe({} as any)
export class Nameless {}
@Pipe({ name: 'wrong', pure: 1 as any })
export class WrongPure {}
export class Undecorated {
  @HostBinding('a') a = 1;
}
export class WithHook {
  ngOnDestroy() {}
}
@Component({ selector: 'app-both', template: '' })
@Directive({ selector: '[appBoth]' })
export class Both {}
