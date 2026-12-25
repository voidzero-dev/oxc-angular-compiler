import { Component, Directive, Input, Output, EventEmitter, Pipe, PipeTransform, TemplateRef } from '@angular/core'

import { Base } from './base'

@Component({ template: '<ng-content select="[x]" />' })
export class Dep<T> { @Input() x: T | undefined; @Input({ required: true }) req: any; @Output() out = new EventEmitter<T>(); @Output() xChange = new EventEmitter<T>() }
@Component({ template: '' })
export class Plain { @Input() x: any }
@Directive()
export class Dir { @Input() d: any; @Output() dChange = new EventEmitter<any>(); @Output() ev = new EventEmitter<any>() }
@Directive({ hostDirectives: [{ directive: Dir, inputs: ['d'] }] })
export class HostDir { @Input() h: any }
@Directive()
export class Tpl<T> { @Input() Tpl!: T; @Input() d: any }
@Pipe({ name: 'unused' })
export class Shout implements PipeTransform { transform(v: any, ..._r: any[]) { return v } }
export class NotDir {}

@Component({
  template: `
    <Dep/> <Dep [x]="a" (out)="fn($event)" req="b" [title]="a" foo="x" #r>text {{ r }} <p x></p></Dep> {{ r }}
    <Dep:button [(x)]="a" (click)="fn($event)" [disabled]="b" [req]="a" [nope]="b" aria-label="x"/> <Plain:svg:rect [x]="a" [nope]="a"/> <Plain:my-el [nope]="a"/>
    <p @Dir @HostDir(d="x" [h]="a" (ev)="fn($event)" #hd) @Dir([(d)]="a" (ev)="fn($event)" nope="x" [nope2]="b" (nope3)="fn()")>{{ hd }}</p>
    <Dep @Dir([d]="a" #dd) @Missing [x]="dd" req/> <Missing/> <NotDir/> <p @NotDir @Plain></p> <Dir/>
    @if (a; as c) { <Dep [x]="c" [req]="c"/> } @for (v of items; track v) { <p @Dir([d]="v" #inner) (click)="fn(inner)"></p> }
    {{ a | Shout:b }} {{ a | shout }} {{ a | Missing }} <ng-content/> <ng-template @Dir #t></ng-template> <ng-container @Dir([d]="a")></ng-container> {{ t }}
    @defer (on viewport(trig)) { <Dep [x]="a" req/> {{ a | Shout }} } <Dep #trig req/>
    <Dep *ngX="a; let y = z" [x]="a" (out)="fn(y)" req @Dir([d]="y")/> <p *ngX="a" @Dir([d]="a")></p> <P></P> <Dep:p></Dep:p>
  `,
})
export class Selectorless extends Base {}

@Component({
  template: '<Dep [x]="\'x\' + a" req @Dir([d]="\'y\' + b" nope=\'\')>\'{{ \'z\' + a }}\' &amp; {{ b }}</Dep> <Plain [x]="a &amp;&amp; b" @Dir([d]="a &amp;&amp; b")/>',
})
export class SelectorlessEscaped extends Base {}
