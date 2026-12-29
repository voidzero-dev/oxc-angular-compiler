/**
 * Components with errors in the syntax of their templates. ngtsc still generates a block, of what
 * its parser made of them. An HTML error leaves no nodes at all, so each has its own component.
 */
import { Component } from '@angular/core'

import { Base, Fmt, Gen, Guard, Later, Two } from './base'

@Component({
  selector: 'app-expressions',
  imports: [Fmt],
  template: `
    {{ }}{{   }} {{ // c }} {{ a // c }} {{ a. }} {{ a.1 }} {{ a . b. }} {{ a?. }} {{ a?.; }} {{ (a.) + b }} {{ a.#b }} {{ #a }} {{ fn(a.) }}
    {{ a = b }} {{ a.b = c }} {{ a?.b = c }} {{ a?.[b] = c }} {{ a[b] = c }} {{ a[] }} {{ a[b }} {{ a[b = c }} {{ a[b.] }} {{ a++ }} {{ ++a }}
    {{ fn( }} {{ fn(a, }} {{ fn(a b) }} {{ fn(a,, b) }} {{ fn(a,) }} {{ a?.(b }} {{ (a }} {{ (a b) + 1 }} {{ a) }} {{ a b }} {{ a; b }} {{ ; }}
    {{ a ? b }} {{ a ? b c }} {{ a ? : b }} {{ a ? b : }} {{ a + }} {{ a + * b }} {{ -a ** b }} {{ ! }} {{ typeof }} {{ a in }} {{ as }}
    {{ [a }} {{ [a b] }} {{ [, a] }} {{ [a, ...] }} {{ [..a] }} {{ {#a} }} {{ {1: a} }} {{ {a b} }} {{ {a: } }} {{ {'a' b} }} {{ {a, , b} }} {{ {a: b }}
    {{ a | }} {{ a | 1 }} {{ a |   | fmt }} {{ a | fmt: }} {{ a | fmt:b: }} {{ | fmt }} {{ (a | ) + b }} {{ a | #b }} {{ a | nope }} {{ a |
    }}
    {{ \`a\${}b\` }} {{ \`a\${ a b }b\` }} {{ \`a\${ [a }b\${ b }c\` }} {{ \`a\${b }} {{ a\`x\${}\` }} {{ 'a }} {{ 1a }} {{ 1.e }} {{ '\\u12' }}
    {{ /a/gg }} {{ /a/xy }} {{ /a }} {{ (a) => {} }} {{ a => }} {{ (a, 1) => a }} {{ (a,) => a }} {{ (a b) => b }} {{ {{ a }} }} {{ a
  `,
})
export class Expressions extends Base {}

@Component({
  selector: 'app-bindings',
  imports: [Fmt, Gen, Guard, Later, Two],
  template: `
    <p (click)="" (focus) (blur)=" " (input)="é" (keyup)="a | fmt" (keydown)="a?.b = c; b" (change)="1++; a++; a?.b++; (a) = b"></p>
    <p (click)=") a" (focus)="{{ a }}" (blur)="a = " (input)="a[b = ] = c" (keydown)="a ? b = c"></p>
    <p [title]="" [id] [gen]="a b" [lang]="{{ a }}" [genOther]="a; b" title="{{ }}{{ a. }}" [attr.x]="a |" lang="é {{ }} {{ a | }}"></p>
    <p [(two)]="" [(other)]="a + b"></p><p two [(other)]="a?.b"></p><p two [(other)]="a!"></p><p two [(other)] [(a:b)]="c"></p>
    <p *guard="; else c"></p> <p *guard="a; else"></p> <p *guard="a else c"></p> <p *guard="let"></p> <p *guard="let a ="></p>
    <p *guard="a as"></p> <p *guard="a as b as c"></p> <p *guard="#a; let- b = c; else ;d">{{ b }}</p> <p *guard=": a, else: b"></p>
    <p *guard="a; 1 b">{{ a }}</p> <p *guard="a; let 'é' = b; else 'c' d"></p> <p *guard="-a; else-b c; let x-y = z"></p> <p *></p>
    <ng-template let-a-b let- let-c="d-e" #x-y # #r #r>{{ c }}</ng-template> <p let-a></p> <p [@]="a" (@)="b" (@an)="c" (@an.nope)="a" on-="a" bind-></p>
    <textarea>é {{  }}{{ a | }} & {{ b }}</textarea> <p i18n>{a, plural, =0 {{{  }}} other {é {{ a. }}{{ }}}}</p> <p [style]="a" [class.]="b"></p>
    <p [id]="-a ** b" (click)="fn(!a **)" [lang]="{\`t\${a}u\${b}\`"></p> <p *guard="a |; let 'é' = b"></p>
    <p *later="a; if (!b **">{{ a }}</p> <p *later="a; if: -b ** c; let d">{{ a }}</p> <p *later="a; if b |  ">{{ a }}</p>
    <p *later="a; if b + 'c\\">{{ a }}</p> <p *later="a; if b + 'c\\" [id]="a"></p> <p *later="a; if: '&nbsp;é' + (b">{{ a }}</p> <p *later="a; if b  ; let c">{{ c }}</p>
    <textarea>{{ // c }}&amp;{{ a }}{{ //d }}</textarea> &amp;{{ // c }} {{ a. }}
  `,
})
export class Bindings extends Base {}

@Component({
  selector: 'app-escaped-bindings',
  imports: [Fmt, Gen, Guard],
  template: '<p *guard="\'a\' + a; else"></p> <p [gen]="\'a\' + b." (click)="\'a\' b">{{ \'a\' | }} {{ fn(\'a\', }}</p>\n<p *guard=\x22a; let y\x22 *gen=\x22\'x\'\x22>{{ y }}</p>\
<ng-template let-u=\x22v\x22 [gen]=\x22\x22 (click)=\x22\x22>{{ u }}</ng-template> <p *guard=\'\'></p> <p [id]=\x22-a ** b\x22></p> <p [@an]=\'\'></p> @switch () { @case (\'a\' b) { {{ \'a\' + }} } }',
})
export class EscapedBindings extends Base {}

@Component({
  selector: 'app-for',
  template: `
    @for (v of items; let i = $index) { {{ v }}{{ i }} <p (click)="fn(v)"></p> } @empty { {{ a }} }
    @for (v of items; track v | fmt) { {{ v }} } @for (v of items; track ) { {{ v }} } @for (v of items; track v; track a) { {{ v }} }
    @for (v items) { {{ a }} } @for ($index of items; track a) {{{ b }}} @for (v of ; track v) { {{ v }} } @for (v of a b; track v) { {{ v }} }
    @for (v of items; track v; let y, z = $odd) { {{ y }}{{ z }} } @for (v of items; track v; nope) { {{ v }} } @for () { {{ a }} }
    @for (v of items; track v) { {{ v }} } @empty (a) { {{ a }} } @for (v of items; track v) { {{ v }} } @empty { {{ a }} } @empty { {{ b }} }
    @for (v of items; track v; let v = $index) { {{ v }} } @for (é of items; track é) { {{ é }} } @empty { {{ a }} }
  `,
})
export class For extends Base {}

@Component({
  selector: 'app-if',
  template: `
    @if () { {{ a }} } @else if (b) { {{ b }} } @else { {{ c }} } @if (a; as b.c) { {{ b }} } @if (a) { {{ a }} } @else if () { {{ b }} }
    @if (a) { {{ a }} } @else (b) { {{ b }} } @if (a; b) { {{ a }} } @if (a; as) { {{ a }} } @if (a; as b; as c) { {{ b }}{{ c }} }
    @if (a) { {{ a }} } @else { {{ b }} } @else { {{ c }} } @if (a b) { {{ a }} } @if (a; as é) { {{ é }} }
  `,
})
export class If extends Base {}

@Component({
  selector: 'app-switch',
  template: `
    @switch () { @case () { {{ a }} } @default (a) { {{ b }} } } @switch (a; b) { @case (1; 2) { {{ a }} } }
    @switch (a) { {{ b }} @case (1) { {{ a }} } @default { x } @default { {{ b }} } } @switch (a b) { @case (a.) { {{ a }} } @nope { {{ b }} } }
  `,
})
export class Switch extends Base {}

@Component({
  selector: 'app-defer',
  template: `
    @defer (when) { {{ a }} } @defer (when ) { {{ a }} } @defer (when a.) { {{ a }} } @defer (on nope) { {{ b }} } @defer (on timer) { {{ a }} }
    @defer (on hover(a, b); on viewport({a: b}); on viewport({trigger: r, x: 1}); when a; when b) { {{ a }} <i #r></i> }
    @defer (a) { {{ a }} } @defer (on idle(1s, 2)) { {{ a }} } @loading (nope) { {{ a }} } @error (a) { {{ b }} } @placeholder (minimum) { {{ c }} }
    @defer (on ) { {{ a }} } @placeholder { {{ b }} } @placeholder { {{ c }} } @defer (prefetch when a |; hydrate never; hydrate when b) { {{ a }} }
  `,
})
export class Defer extends Base {}

@Component({
  selector: 'app-unknown',
  template: `
    @nope { {{ a }} } @nope (a; b) { {{ b }} } <ng-content select="a"><p [title]="a."></p></ng-content> <p ngNonBindable [x]="a.">{{ a. }}</p>
  `,
})
export class Unknown extends Base {}

@Component({ selector: 'app-let', template: `@let = a.; @let x = ; {{ x }} @let x = b c; @let  y=a.; {{ y }}` })
export class Let extends Base {}

@Component({ selector: 'app-let-name', template: `{{ a }} @let 1a = b;` })
export class LetName extends Base {}

@Component({ selector: 'app-i18n-error', template: `<p i18n-innerHTML="m" innerHTML="x">{{ a }}</p>` })
export class I18nError extends Base {}

@Component({ selector: 'app-html-error', template: `<p>{{ a }}</b>` })
export class HtmlError extends Base {}

@Component({ selector: 'app-i18n-nested', template: `<p i18n><b i18n>{{ a }}</b> <!-- i18n -->{{ b }}</p> {{ a + }} {{ b` })
export class I18nNested extends Base {}
