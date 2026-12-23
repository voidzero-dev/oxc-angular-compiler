/**
 * Components whose templates use one variable in many places. ngtsc writes a variable in two
 * parentheses only from the first expression on that needs them, so the text depends on the order.
 * The formatter would remove the parentheses, so this file is where it does not look.
 */
import { Component, Directive, Input, Pipe, PipeTransform, TemplateRef } from '@angular/core'

@Directive({ selector: '[gen]' })
export class Gen<T, U> {
  @Input() gen!: T
  @Input() genOther!: U
}

@Directive({ selector: '[each]' })
export class Each<T> {
  @Input() eachOf!: T[]
  @Input() eachBy: unknown
  constructor(readonly template: TemplateRef<{ $implicit: T; idx: number }>) {}
  static ngTemplateContextGuard<T>(
    _dir: Each<T>,
    _ctx: unknown,
  ): _ctx is { $implicit: T; idx: number } {
    return true
  }
}

@Pipe({ name: 'fmt' })
export class Fmt implements PipeTransform {
  transform(value: unknown, ..._rest: unknown[]): any {
    return value
  }
}

class Base {
  a: any
  b: any
  items: any[] = []
  fn(...args: any[]): any {
    return args
  }
}

@Component({
  selector: 'app-operators',
  template: `
    @for (v of items; track v) {
      {{ (v) }} {{ v }} {{ v + 1 }} {{ v }} {{ (v) }}
    }
    @for (v of items; track v) {
      {{ (v) ** 2 }} {{ (v ?? a) }} {{ ((v)) + (b) }} {{ 1 - v }}
    }
    @for (v of items; track v; let i = $index) {
      {{ !v }} {{ -(v) }} {{ typeof v }} {{ void (v) }} {{ i ? v : (i) }} {{ [v, ...v] }} {{ [i] }}
    }
    @for (v of items; track v) {
      {{ { a: v, ...v } }} {{ { v } }} {{ v! }} {{ (v)!.id }} {{ $any(v) }} {{ $any(v).id }}
    }
  `,
})
export class Operators extends Base {}

/** The first use of each reference declares its variable, as it comes before the element. */
@Component({
  selector: 'app-first-use',
  imports: [Fmt, Gen],
  template: `
    {{ (r0) }} {{ r0 }} {{ (r0) }} {{ r0.x }} <input #r0 />
    {{ ((r1)) }} {{ r1 }} {{ (r1) }} {{ r1.x }} <input #r1 />
    {{ r2 + 1 }} {{ r2 }} {{ (r2) }} {{ r2.x }} <input #r2 />
    {{ 1 - r3 }} {{ r3 }} {{ (r3) }} {{ r3.x }} <input #r3 />
    {{ (r4) ?? a }} {{ r4 }} {{ (r4) }} {{ r4.x }} <input #r4 />
    {{ r5 ?? a }} {{ r5 }} {{ (r5) }} {{ r5.x }} <input #r5 />
    {{ (r6) ** 2 }} {{ r6 }} {{ (r6) }} {{ r6.x }} <input #r6 />
    {{ !r7 }} {{ r7 }} {{ (r7) }} {{ r7.x }} <input #r7 />
    {{ -(r8) }} {{ r8 }} {{ (r8) }} {{ r8.x }} <input #r8 />
    {{ typeof r9 }} {{ r9 }} {{ (r9) }} {{ r9.x }} <input #r9 />
    {{ void (r10) }} {{ r10 }} {{ (r10) }} {{ r10.x }} <input #r10 />
    {{ r11 ? 1 : 2 }} {{ r11 }} {{ (r11) }} {{ r11.x }} <input #r11 />
    {{ a ? r12 : (r12) }} {{ r12 }} {{ (r12) }} {{ r12.x }} <input #r12 />
    {{ [r13] }} {{ r13 }} {{ (r13) }} {{ r13.x }} <input #r13 />
    {{ [...r14] }} {{ r14 }} {{ (r14) }} {{ r14.x }} <input #r14 />
    {{ [(r15)] }} {{ r15 }} {{ (r15) }} {{ r15.x }} <input #r15 />
    {{ { k: r16 } }} {{ r16 }} {{ (r16) }} {{ r16.x }} <input #r16 />
    {{ { ...r17 } }} {{ r17 }} {{ (r17) }} {{ r17.x }} <input #r17 />
    {{ { r18 } }} {{ r18 }} {{ (r18) }} {{ r18.x }} <input #r18 />
    {{ r19! }} {{ r19 }} {{ (r19) }} {{ r19.x }} <input #r19 />
    {{ (r20)!.id }} {{ r20 }} {{ (r20) }} {{ r20.x }} <input #r20 />
    {{ r21.id }} {{ r21 }} {{ (r21) }} {{ r21.x }} <input #r21 />
    {{ r22?.id }} {{ r22 }} {{ (r22) }} {{ r22.x }} <input #r22 />
    {{ (r23).id }} {{ r23 }} {{ (r23) }} {{ r23.x }} <input #r23 />
    {{ (r24)?.id.x }} {{ r24 }} {{ (r24) }} {{ r24.x }} <input #r24 />
    {{ r25[a] }} {{ r25 }} {{ (r25) }} {{ r25.x }} <input #r25 />
    {{ a[r26] }} {{ r26 }} {{ (r26) }} {{ r26.x }} <input #r26 />
    {{ r27?.[a] }} {{ r27 }} {{ (r27) }} {{ r27.x }} <input #r27 />
    {{ a?.[r28] }} {{ r28 }} {{ (r28) }} {{ r28.x }} <input #r28 />
    {{ r29(1) }} {{ r29 }} {{ (r29) }} {{ r29.x }} <input #r29 />
    {{ r30?.(1) }} {{ r30 }} {{ (r30) }} {{ r30.x }} <input #r30 />
    {{ fn(r31) }} {{ r31 }} {{ (r31) }} {{ r31.x }} <input #r31 />
    {{ a?.(r32) }} {{ r32 }} {{ (r32) }} {{ r32.x }} <input #r32 />
    {{ r33.fn(r33.x) }} {{ r33 }} {{ (r33) }} {{ r33.x }} <input #r33 />
    {{ $any(r34) }} {{ r34 }} {{ (r34) }} {{ r34.x }} <input #r34 />
    {{ $any(r35).id }} {{ r35 }} {{ (r35) }} {{ r35.x }} <input #r35 />
    {{ r36 | fmt }} {{ r36 }} {{ (r36) }} {{ r36.x }} <input #r36 />
    {{ (r37 | fmt).x }} {{ r37 }} {{ (r37) }} {{ r37.x }} <input #r37 />
    {{ a | fmt: r38 }} {{ r38 }} {{ (r38) }} {{ r38.x }} <input #r38 />
    {{ items.map((q) => r39) }} {{ r39 }} {{ (r39) }} {{ r39.x }} <input #r39 />
    {{ items.map((q) => (r40)) }} {{ r40 }} {{ (r40) }} {{ r40.x }} <input #r40 />
    {{ items.map((q) => q + r41) }} {{ r41 }} {{ (r41) }} {{ r41.x }} <input #r41 />
    {{ \`a\${r42}\` }} {{ r42 }} {{ (r42) }} {{ r42.x }} <input #r42 />
    {{ fn\`a\${r43}\` }} {{ r43 }} {{ (r43) }} {{ r43.x }} <input #r43 />
    {{ /a/.test(r44) }} {{ r44 }} {{ (r44) }} {{ r44.x }} <input #r44 />
    {{ a === r45 }} {{ r45 }} {{ (r45) }} {{ r45.x }} <input #r45 />
    {{ r46 in a }} {{ r46 }} {{ (r46) }} {{ r46.x }} <input #r46 />
    <div [gen]="(s0) | fmt" [genOther]="s0" (click)="s0.x = (s0)"></div><input #s0 />
    <div [title]="(s1)" [class.a]="s1" (click)="s1.x = (s1)"></div><input #s1 />
    <div (click)="(s2).x = s2; s2.fn($event, (s2))"></div><input #s2 />
    @if ((s3); as v) { {{ v }} {{ s3 }} } @else if (s3.x) { {{ (s3) }} } <input #s3 />
    @switch ((s4)) { @case (s4) { {{ s4 }} } @case ((s4)) { {{ (s4) }} } } <input #s4 />
    @for (v of (s5); track s5) { {{ s5 }} } <input #s5 />
    @for (v of items; track v) {
      {{ ($index) }} {{ $index }} {{ $first ?? ($first) }} {{ $first }} {{ fn(($last), $last) }}
    }
  `,
})
export class FirstUse extends Base {}

@Component({
  selector: 'app-access',
  imports: [Fmt],
  template: `
    @let v = a;
    @let w = (v);
    {{ v.x }} {{ v }} {{ v?.x }} {{ v?.x.y }} {{ v[w] }} {{ v?.[w] }} {{ v.fn(w, v) }} {{ v?.fn(v) }}
    @let x = b.c;
    {{ fn(x) }} {{ x(1) }} {{ (x)(1) }} {{ x?.(x) }} {{ x.fn?.(x.x) }} {{ x === x }} {{ x.x === x }}
    @let y = b;
    {{ y | fmt }} {{ y | fmt: y }} {{ (y | fmt).x }} {{ items.map((q) => y) }} {{ items.map((y) => y) }}
    {{ items.map((q) => q.x + y) }} {{ y }}
    @let z = b;
    {{ \`a\${z}b\${(z)}\` }} {{ fn\`a\${z}\` }} {{ /a/g.test(z) }} {{ z in z }} {{ z }} {{ 1e21 }} {{ 1e-7 }}
  `,
})
export class Access extends Base {}

@Component({
  selector: 'app-bindings',
  imports: [Each, Fmt, Gen],
  template: `
    <input #r (input)="a = r.value; r.value = (r).value" [title]="r.value" (blur)="fn(r, $event)" />
    <div [gen]="r" [genOther]="(r)" #d></div>
    <div *each="let v of items; let i = idx; by: a" [gen]="v" [genOther]="v + i" (click)="fn(v)">{{ (v) }}</div>
    <ng-template each [eachOf]="[r]" let-e><p [class.x]="(e)" [style.width]="e">{{ e }}</p></ng-template>
    {{ (r) }} {{ d }} {{ r }}
  `,
})
export class Bindings extends Base {}

@Component({
  selector: 'app-blocks',
  template: `
    @if (a; as v) {
      @if ((v); as w) { {{ w }} } @else if (v && !v.x) { {{ (v) }} }
      @switch (v) { @case (v.x) { {{ v }} } @case ((v)) { <b (click)="v.x = v">{{ v }}</b> } @default {} }
      @for (w of v.list; track (w).id) { <i (click)="w.x = v; b = (w)"></i> {{ w }} }
    }
    @defer (when (a); prefetch when a.x) { {{ a }} }
  `,
})
export class Blocks extends Base {}
