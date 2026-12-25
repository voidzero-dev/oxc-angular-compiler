/**
 * Components for what the specs and the projects outside the repository have no case for. ngtsc
 * reports errors for some, but not in the templates' syntax: see `recovery.ts` for those.
 */
import {
  Component, Directive, EventEmitter, HostBinding, HostListener, Input, booleanAttribute,
  contentChild, input, model, output, signal,
} from '@angular/core'
import { FormField, form } from '@angular/forms/signals'

import { Base, Fmt, Gen, Guard, Shared, Slots, Two } from './base'

const computed = 'computed'

@Component({
  selector: 'app-circular',
  imports: [Gen, Two],
  template: `
    <p #r="gen" [gen]="r.value" [genOther]="1"></p>
    <p #s="gen" [gen]="t.value"></p><p #t="gen" [gen]="s.value"></p>
    <ng-template #u="gen" [gen]="u.value"></ng-template>
  `,
})
export class Circular extends Base {}

@Component({
  selector: 'app-calls',
  template: `
    @let l = fn;
    {{ l() }} {{ l(a) }} {{ l(a, b) }} {{ l(l) }} {{ (l)(l, 1) }} {{ $any(l)(1) }}
    @for (v of items; track v) { {{ v(1, 2) }} {{ v() }} {{ v(v) }} }
    <input #r /> {{ r() }} {{ r(1, r) }} {{ $safeNavigationMigration(a?.b) }} {{ $any(a, b) }} {{ this.$any(a) }}
  `,
})
export class Calls extends Base {}

@Component({
  selector: 'app-safe',
  imports: [Fmt],
  template: `
    {{ (-a)?.x }} {{ (a + b)?.x }} {{ (a ? b : a)?.x }} {{ (!a)?.x }} {{ (typeof a)?.x }} {{ (void a)?.x }}
    {{ (a!)?.x }} {{ a()?.x }} {{ [a]?.x }} {{ ({k: a})?.x }} {{ (a | fmt)?.x }} {{ fn(...a)?.x }}
    {{ (-fn(a))?.x }} {{ (fn(a) + b)?.x }} {{ (a ? fn(b) : a)?.x }} {{ (!fn(a))?.x }} {{ (typeof fn(a))?.x }}
    {{ (void fn(a))?.x }} {{ fn(a)!?.x }} {{ a?.b?.c }} {{ a?.b.c?.d }} {{ a?.[0]?.x }} {{ a?.()?.x }} {{ a[0]?.x }}
    {{ (\`a\${fn(a)}\`)?.x }} {{ (/a/)?.x }} {{ ((q) => q)?.x }} {{ [...items]?.x }} {{ (a ?? fn(b))?.x }}
    {{ a?.b() }} {{ a?.b?.() }} {{ a?.b?.()?.c }} {{ fn(a)?.b() }} {{ fn(a)?.b?.() }} {{ fn(a)?.[1] }}
  `,
})
export class Safe extends Base {}

@Component({
  selector: 'app-literals',
  template: '{{ `$` }} {{ `$a $$ ${a} \\$ {a}` }} {{ `\\`` }} {{ `$\\{a}` }} {{ "$" }} {{ `$${a}$` }}' +
   " {{ 'q\"\\'' }} {{ 1e21 }} {{ 1e-7 }} {{ .5 }} {{ 1_000 }} {{ 123456789012345680000 }} {{ 1e400 }} {{ 'a\\u00e9\\n' }}",
})
export class Literals extends Base {}

@Component({
  selector: 'app-triggers',
  template: `
    <button #out></button>
    @let notRef = a;
    @defer (on hover(out); on interaction(inside); on viewport(out); prefetch on hover(missing); hydrate on hover) {
      <b #mine></b>
    } @placeholder { <i #inside></i> }
    @defer (on hover(mine); on viewport(notRef)) { <b #mine></b> } @placeholder { <i #mine></i> <u></u> }
    @defer (on hover; prefetch on interaction) { a } @placeholder { <i></i> <u></u> }
    @defer (on interaction; on viewport) { a } @placeholder { <i></i> }
    @defer (on immediate; on timer(1s); on idle) { a } @placeholder { text }
    @defer (on hover(ph); on viewport({trigger: ph, rootMargin: a})) { a } @placeholder { @let ph = b; {{ ph }} }
    @defer (on hover(tpl); on interaction(dirRef)) { a }
    <ng-template #tpl></ng-template><ng-template #dirRef #dirRef></ng-template>
  `,
})
export class Triggers extends Base {}

@Component({
  selector: 'app-icu',
  imports: [Fmt],
  template: `
    <p i18n>{a, plural, =0 {none {{ b }}} =1 {one <b>{{ a | fmt }}</b>} other {{{ b }} {{ x // i18n(ph="2") }} {{ y // i18n(ph="1") }} {{ z // i18n(ph="a b") }}}}</p>
    <p i18n>{a, select, x {{{ y // i18n(ph="1") }} {b, plural, =0 {{{ b }} text}} } other {t}}</p>
    {a, plural, =0 {none {{ b }}} other {text}}
    <span i18n>text {a, select, x {y} other {{{ fn(a) }}}} {{ b }}</span>
  `,
})
export class Icu extends Base { x: any; y: any; z: any }

@Component({
  selector: 'app-entities',
  imports: [Guard, Gen],
  template: `
    <p *guard="a &amp;&amp; b; else c"></p>
    <ng-template [guard]="a &amp;&amp; b"></ng-template>
    <ng-template [guard]=" a &lt; b " [guardElse]="b &gt; a"><p (click)="fn(a &amp;&amp; b)">{{ a &amp;&amp; b }}</p></ng-template>
    <p [gen]="a &amp;&amp; b" title="x &amp; {{ a }} &amp; {{ b }}" [class.x]="a &#38;&#38; b"></p>
    @for (v of a &amp;&amp; b; track v) { {{ v }} }
    @if (a &amp;&amp; b; as c) { {{ c }} }
    {{ a &amp;&amp; b }} é {{ "é" + a }} <p title="é {{ a }}" [gen]="'é' + a">é {{ a }}</p>
  `,
})
export class Entities extends Base {}

@Component({
  selector: 'app-attrs',
  imports: [Gen, Two],
  template: `
    <p __proto__="x" gen="y" constructor="z" i18n-title="m" title="t"></p>
    <xhtml:P [title]="a" (click)="fn()"></xhtml:P> <svg:RECT [attr.x]="a" [x]="b"></svg:RECT> <math:mi [x]="b"></math:mi>
    <svg><rect [x]="b" /><foreignObject><p [title]="a"></p></foreignObject><a [href]="a"></a></svg>
    <p [(two)]="a" (twoChange)="fn($event)" two="x"></p>
    <p [(other)]="a" two></p> <p [(value)]="a"></p>
    <ng-template [(two)]="a" [(value)]="b"></ng-template>
    <p *two="a" [(other)]="b"></p>
    <p two [other]="a" (otherChange)="fn($event)"></p>
    <my-el [foo]="a" (bar)="fn($event)" foo-bar></my-el> <unknown [x]="a"></unknown>
    <ng-container [title]="a" (x)="fn()"></ng-container> <ng-content [select]="a" select="b"></ng-content>
    <p class="a b  a" [class]="a" [style]="b" [class.x]="a" [style.width.px]="b" [attr.for]="a" [for]="a" [tabindex]="1"></p>
    <img (load)="fn($event)" (window:resize)="fn($event)" (document:click)="fn($event)" (body:click)="fn($event)" />
    <p (keydown.enter)="fn($event); a = $event; a.b = 1; a[b] = 2; a ??= b"></p>
  `,
})
export class Attrs extends Base {}

@Directive({ selector: '.twice' })
export class Twice { @Input() twiceIn: any }

@Component({
  selector: 'app-twice',
  imports: [Twice],
  template: `<p class="twice twice" #r [twiceIn]="a">{{ r }}</p>`,
})
export class TwiceUser extends Base {}

@Directive({ selector: '[h1]', hostDirectives: [{ directive: Shared, inputs: ['shared: one'], outputs: ['sharedChange: oneChange'] }] })
export class H1 {}
@Directive({ selector: '[h2]', hostDirectives: [{ directive: Shared, inputs: ['shared: one', 'more'], outputs: ['sharedChange: twoChange', 'ev'] }] })
export class H2 {}
@Directive({ selector: '[h3]', hostDirectives: [{ directive: Shared, inputs: ['shared: three'], outputs: ['ev: three'] }] })
export class H3 {}
@Directive({ selector: '[h4]', hostDirectives: [{ directive: Shared, inputs: ['shared: three', 'more'], outputs: ['sharedChange: threeChange'] }] })
export class H4 {}

@Component({
  selector: 'app-hosts',
  imports: [H1, H2, H3, H4],
  template: `
    <p h1 h2 [one]="a" [more]="b" (oneChange)="fn($event)" (twoChange)="fn($event)" (ev)="fn($event)"></p>
    <p h1 h2 [(one)]="a" #r="shared"></p>
    <p h2 h1 [(one)]="a" #r2="shared"></p>
    <p h1 h2 h3 h4 [one]="a" [three]="b" [(three)]="b" one="x"></p>
    <p h3 h4 [(three)]="b"></p>
    <p h1 [(one)]="a" #r3="shared" (click)="r3.shared = a"></p>
    <ng-template h1 h2 h3 #t="shared" [one]="a"></ng-template>
  `,
})
export class Hosts extends Base {}

@Component({
  selector: 'app-projection',
  imports: [Slots],
  template: `
    <app-slots>
      @if (a) { <p x></p> text } @else if (b) { <b class="c"></b><b></b> } @else { <b></b> @let q = a; }
      @for (v of items; track v) { <p class="A"></p> <!-- c --> <p x></p> } @empty { <b></b> {{ a }} }
      @switch (a) { @case (1) @case (2) { <p x></p>t } @default { <p x *ngIf="a"></p><i></i> } }
      @defer (when a) { <p x></p> t } @placeholder { <p x></p> t }
      @if (b) { <ng-container x></ng-container><ng-template x></ng-template> <svg:b class="a"></svg:b> <app-slots x></app-slots> }
    </app-slots>
    <app-slots-alias></app-slots-alias><p app-slots>@if (a) { <p x></p> text }</p>
  `,
})
export class Projection extends Base {}

@Component({
  selector: 'app-track',
  template: `
    @for (v of items; track v) { <p (click)="fn(v, $index, $count)">{{ $odd }}</p> } @empty { {{ a }} }
    @for (v of items; track fn(v, $index, a, w, r)) { @for (w of v; track v) { {{ w }}{{ $index }} } }
    @for (v of items; track $count; let c = $count, o = $odd, e = $even, l = $last, f = $first, i = $index) { {{ c }}{{ o }}{{ e }}{{ l }}{{ f }}{{ i }} }
    @for ((v of items); track (v)) { {{ v }} } @for (v of items; track v; let v2 = $index; let v3 = $index) { {{ v2 }} }
    <input #r />
    @if (a) { a } @else { b } @if (a; as x) { {{ x }} } @else if (b; as y) { {{ y }} } @else { {{ a }} }
    @switch (a) { @default { d } @case (1) { @if (a) { {{ a }} } } } @switch (a) { } @switch (a) { @default { <p (click)="a = 1"></p> } }
    @if (a) { @let z = a; <p (click)="fn(z)"></p> @if (z) { {{ z }} } } {{ a }}
  `,
})
export class Track extends Base {}

@Directive({ selector: '[sig]' })
export class Sig<T> {
  sig = input<T>()
  req = input.required<T, any>({ alias: 'reqAlias', transform: (v: any) => v })
  mod = model<T>()
  modReq = model.required<T>()
  out = output<T>()
  child = contentChild<T>('x')
  @Input({ transform: booleanAttribute }) flag!: boolean
  @Input({ required: true, alias: 'r-e.q' }) aliased: any
  @Input('quo"te\'d') 'non-ident': any
  @Input() protected prot: any
  @Input() private priv: any
  @Input() readonly ro: any
  declare private dummy: any
}

@Component({
  selector: 'app-signals',
  imports: [Sig],
  template: `
    <p sig></p> <p [sig]="a" [reqAlias]="b" [(mod)]="a" [(modReq)]="b" (out)="fn($event)" flag [r-e.q]="a"></p>
    <p [sig]="a" [flag]="b" [prot]="a" [priv]="a" [ro]="b" (modChange)="fn($event)"></p>
    <p sig="x" reqAlias="y" flag="true" r-e.q="z" ro mod="v"></p>
  `,
})
export class Signals extends Base {}

@Component({
  selector: 'app-host, [app-host], app-host-alias.x, *',
  template: '',
  host: {
    '[title]': 'a.b',
    '[attr.x]': "a ? 'x' : b",
    '[class.c]': 'a?.b.c',
    '[style.width.px]': 'a?.[b]',
    '(click)': 'fn($event, `a${b}`); a = 1',
    '(window:resize)': 'fn($event.target)',
    '( document : keydown.enter )': 'fn(...a)',
    '(animate.enter)': 'fn($event)',
    '[animate.leave]': 'a',
    '[id]': 'fn(\'x\', a, b?.c, b?.(1), [a, b], {k: a}, -a, !a, typeof a, void a, a!, (a), a ? b : a, a + b, `q${a}`, fn`t${b}`, a?.[1], (p) => p + a, /r/.test(b), [...a], a.b.c)',
    '(focus)': 'a = \'x\'; b.c = a; fn(b[0]); b?.x(); b?.()',
    'static': 'text',
    [computed]: 'x',
    '(blur)': computed,
    'é': 'é',
    '[lang]': '"é" + a',
  },
})
export class HostComponent extends Base {
  @HostBinding() id1 = 1
  @HostBinding('attr.y') y = 1
  @HostBinding('class.z') 'string-name' = 1
  @HostBinding('style.w') get w() { return 1 }
  @HostBinding(computed) unknownName = 1
  @HostBinding('animate.enter') enter = 'x'
  @HostListener('click', ['$event', 'a.b', '$event.target.value', "'q\\'' + a", computed]) onClick(..._a: any[]) {}
  @HostListener('window:scroll') onScroll() {}
  @HostListener('animate.leave', ['$event']) 'string-method'(..._a: any[]) {}
  @HostListener(computed) onComputed() {}
}

@Directive({ selector: 'input[x], textarea', host: { '[value]': 'a' } })
export class HostDirective extends Base {}

@Component({
  selector: 'app-circular2',
  imports: [Gen, Guard],
  template: `
    <p #q="gen" [genOther]="1" [gen]="q.value"></p>
    <p *gen="1; other: a" #n="gen"></p>
    <ng-template #g="gen" [genOther]="1" [gen]="g.value"><p #p="gen" [genOther]="g" [gen]="p"></p></ng-template>
    <p *guard></p> <p *guard="let x"></p> <p *guard="let x = y; let z">{{ x }}{{ z }}</p> <ng-template guard="x" guardElse></ng-template>
    <p *guard="a as b; else c as d">{{ b }}{{ d }}</p>
  `,
})
export class Circular2 extends Base {}

@Component({
  selector: 'app-escaped',
  imports: [Fmt],
  template: '<p i18n>\'{a, plural, =0 {none \'{{ \'x\' + b }}\'} other {{{ \'y\' | fmt:\'z\' }}}}</p>\n@if (a === \'\\n\'; as x) {\t{{ x }} }\n@for (v of [\'a\', \'b\']; track v + \'\') { {{ \'\' + v }} } @let l = \'q\' + a; <p title="\'{{ \'a\' + b }}\' {{ b }}" [title]="\'x\' + a" (click)="fn(\'x\', a)" *ngX="let y of \'a\' + b; let z = z"></p>\u00e9{{ a }}\x41{{ b }}\u{1F600}{{ a }}\
  {{ b }} &amp; {{ \'x\' + a }}',
})
export class Escaped extends Base {}

/** Spans count UTF-16 units, and the index in the text after the entities are read. */
@Component({
  selector: 'app-astral',
  imports: [Fmt, Guard],
  template: `
    <p title="😀 {{ a }} é {{ b }} &amp; {{ '😀' + a }} {{ b }}">😀 {{ a }} &lt; {{ b }} é&nbsp;{{ a }} {{ a &lt; '😀' }} {{ b }}</p>
    <textarea>é {{ a }}&amp;{{ b }} & {{ a }}</textarea> <title>{{ a }}&amp;{{ b }} & {{ a }} &nope; {{ b }}</title>
    <p *guard="'😀' + a &lt; b as x; else a">{{ x }}</p> <p [title]="'é' + a" (click)="fn('é', a)" *guard="let 'é' = b"></p>
    {{ '/é/' + a }} {{ (x) => x + 1 }} &amp; {{ ( x ) => x }} {{ /a/ }} {{   /b/g   }} &#x1F600; {{ [ /c/ ] }} {{ / é/.test(a) }}
    @let x = '😀' + a; {{ x }} @if (a + '😀'; as y) { {{ y }} } @for (v of [a, 'é']; track v + 'é'; let i = $index) { {{ i }} }
    <p i18n>{a, plural, =0 {é {{ b }}} other {{{ 'é' + a }}{{ b }}}}</p> <p [@an]="" title="é"></p><p [@an] é></p>
    <p [title]="'&nbsp;' + a" (click)="fn('&nbsp;é', (x) => x + a)" *guard="'&nbsp;' + a; let 'é' = b">{{ '&nbsp;' + a }}</p>
    <textarea>é {{ (x) => x }}</textarea> {{ {\`k\`: a} }} {{ a &amp;&amp; 'é' + b.c }}
  `,
})
export class Astral extends Base {}

@Directive({ selector: '[h5]', hostDirectives: [{ directive: Shared, inputs: ['shared: five'], outputs: ['sharedChange: fiveChange'] }] })
export class H5 {}
@Directive({ selector: '[h6]', hostDirectives: [{ directive: Shared, inputs: ['shared: six'], outputs: ['sharedChange: sixChange'] }] })
export class H6 {}
@Directive({ selector: '[h7]', hostDirectives: [{ directive: Shared, inputs: ['shared: seven'], outputs: ['sharedChange: fiveChange'] }] })
export class H7 {}

@Component({
  selector: 'app-conflicts',
  imports: [H5, H6, H7],
  template: `<p h5 h6 h7 [five]="a" [six]="a" [seven]="b" (fiveChange)="fn()"></p>
    <ng-template h5 h6><p h6 h5></p></ng-template> <p *h5 h6 h7></p>`,
})
export class Conflicts extends Base {}

@Component({
  selector: 'app-forms',
  imports: [FormField],
  template: `
    <input [formField]="f.x" /> <input type="checkbox" [formField]="f.b" /> <input type="radio" value="x" [formField]="f.x" />
    <input [formField]="f?.x" /> <input type="radio" value="x" [formField]="f?.x" /> <input type="radio" value="x" [formField]="g()" />
    <input type="number" [formField]="f.n" /> <input type="date" [formField]="f.d" min="x" [max]="a" /> <input [type]="a" [formField]="f.x" min="1" />
    <textarea [formField]="f.x" [value]="a"></textarea> <select [formField]="f.x" [attr.DISABLED]="a"></select> <my-el [formField]="f.x"></my-el>
    <input type="radio" [value]="a" [formField]="f.x" /> <input type="radio" [formField]="f.x" /> <input type="radio" value="{{ a }}" [formField]="a.b?.()" />
    <input type="radio" value="x" [formField]="a &amp;&amp; f.x" /> <input type="text" [formField]="f.x" readonly required [class.a]="a" [style.x]="b" [attr.min]="a" />
    <input type="time" [formField]="f.d" /> <input type="range" [formField]="f.n" /> <input type="color" formField="x" /> <input type [formField]="f.x" />
    <ng-template [formField]="f.x"></ng-template> <input type="month" [formField]="f!.x" (input)="fn($event)" #r /> {{ r }}
  `,
})
export class Forms extends Base {
  model = signal({ x: '', b: true, n: 1, d: new Date() })
  f = form(this.model)
  g() { return this.f.x }
}

@Component({
  selector: 'app-deep',
  imports: [Gen, Slots, Guard],
  template: `
    <div [title]="a"><unknown-el [x]="b"><p [gen]="a" [nope]="b"><b [nope]="a"></b></p></unknown-el></div>
    <ng-template><i [nope]="a"><ng-content><b [nope]="a"></b></ng-content></i></ng-template>
    <p *guard="a"><u [nope]="a"></u></p> @if (a) { <u [nope]="a"></u> } <app-slots [nope]="b"><b x></b></app-slots>
    <svg><rect [nope]="a" /></svg>
  `,
})
export class Deep extends Base {}
