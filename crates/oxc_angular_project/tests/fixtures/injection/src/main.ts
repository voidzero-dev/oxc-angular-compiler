import {
  Attribute,
  Component,
  Directive,
  ElementRef,
  Inject,
  Injectable,
  NgModule,
  Optional,
  Pipe,
  PipeTransform,
  TemplateRef,
} from '@angular/core';
import { Gone } from './gone';
import {
  Alias,
  Base,
  Between,
  Both,
  Decorated,
  Kind,
  Merged,
  Missing,
  NeedsService,
  OnlyType,
  Overloads,
  Renamed,
  Service,
  Space,
} from './index';
import * as all from './index';
import Standard, { Shape } from './types';
import type { Service as TypeOnly } from './types';

/** All of these have a value, or a token. */
@Component({ selector: 'app-fine', template: '' })
export class Fine {
  constructor(
    service: Service,
    base: Base | null,
    both: Both,
    merged: Merged,
    kind: Kind,
    inner: Space.Inner,
    exported: OnlyType,
    member: all.Service,
    @Optional() element: ElementRef<HTMLElement>,
    template: TemplateRef<unknown>,
    @Inject('shape') shape: Shape,
    @Attribute('role') role: Alias,
  ) {}
}

/** The first type without a value is an error, and the class has no metadata. */
@Component({ selector: 'app-interface', template: '<app-fine />', imports: [Fine] })
export class WithInterface {
  constructor(service: Service, shape: Shape, alias: Alias) {}
}
@Component({ selector: 'app-alias', template: '' })
export class WithAlias {
  constructor(private readonly alias: Alias | null) {}
}
@Directive({ selector: '[appRenamed]' })
export class WithRenamed {
  constructor(@Optional() renamed: Renamed) {}
}
@Directive({ selector: '[appMember]' })
export class WithMember {
  constructor(member: all.Shape) {}
}
@Directive({ selector: '[appHidden]' })
export class WithHidden {
  constructor(hidden: Space.Hidden) {}
}
@Directive({ selector: '[appDefault]' })
export class WithDefault {
  constructor(standard: Standard) {}
}
@Directive({ selector: '[appPackage]' })
export class WithPackage {
  constructor(pipe: PipeTransform) {}
}
@Directive({ selector: '[appMissing]' })
export class WithMissing {
  constructor(missing: Missing) {}
}
@Directive({ selector: '[appGone]' })
export class WithGone {
  constructor({ gone }: Gone) {}
}
@Directive({ selector: '[appTypeOnly]' })
export class WithTypeOnly {
  constructor(typeOnly: TypeOnly) {}
}
@Pipe({ name: 'withPipe' })
export class WithPipe {
  constructor(shape: Shape) {}
  transform() {}
}
@NgModule({ imports: [Fine] })
export class WithModule {
  constructor(shape: Shape) {}
}

/** A directive that only others extend can have any, and a type of the file is found too. */
@Directive()
export class Abstract {
  constructor(shape: Shape) {}
}
interface Local {}
@Directive({ selector: '[appLocal]' })
export class WithLocal {
  constructor(local: Local) {}
}
@Directive({ selector: '[appUntyped]' })
export class WithUntyped {
  constructor(untyped) {}
}
@Directive({ selector: '[appText]' })
export class WithText {
  constructor(text: string) {}
}

/** Others see classes without metadata. */
@Component({ selector: 'app-user', template: '', imports: [Fine, WithInterface, WithPipe] })
export class User {}
@NgModule({ imports: [WithModule], exports: [WithAlias] })
export class UserModule {}
@Directive({ selector: '[appChild]' })
export class Child extends WithRenamed {}

@Injectable()
export class NotChecked {
  constructor(shape: Shape) {}
}

/** A constructor with parameters is only inherited from a class with a decorator. */
@Component({ selector: 'app-inherits', template: '' })
export class Inherits extends NeedsService {}
@Directive({ selector: '[appInheritsBetween]' })
export class InheritsBetween extends Between {}
@Directive({ selector: '[appInheritsDecorated]' })
export class InheritsDecorated extends Decorated {}
@Directive({ selector: '[appInheritsOverloads]' })
export class InheritsOverloads extends Overloads {}
@Directive({ selector: '[appInheritsAbstract]' })
export class InheritsAbstract extends Abstract {}
@Directive({ selector: '[appInheritsNone]' })
export class InheritsNone extends Base {}
@Directive({ selector: '[appOwn]' })
export class Own extends NeedsService {
  constructor(service: Service) {
    super(service);
  }
}
@Directive({ selector: '[appInheritsPackage]' })
export class InheritsPackage extends TemplateRef<unknown> {}
