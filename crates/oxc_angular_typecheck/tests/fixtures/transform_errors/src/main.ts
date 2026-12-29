// The transforms of inputs that are functions of another file.
import { Component, Directive, Input } from '@angular/core'
import {
  alias,
  arrow,
  fromHidden,
  fromHiddenArgument,
  fromHiddenClass,
  fromShown,
  generic,
  nothing,
  overloaded,
  rest,
  text,
  Tools,
  untyped,
} from './functions'
import * as functions from './functions'

@Directive({ selector: '[shown]' })
export class ShownInput {
  @Input({ transform: fromShown }) shown = ''
}

@Directive({ selector: '[hidden]' })
export class HiddenInput {
  @Input({ transform: fromHidden }) hidden = ''
}

@Directive({ selector: '[hiddenClass]' })
export class HiddenClassInput {
  @Input({ transform: fromHiddenClass }) hiddenClass = ''
}

@Directive({ selector: '[hiddenArgument]' })
export class HiddenArgumentInput {
  @Input({ transform: fromHiddenArgument }) hiddenArgument = ''
}

@Directive({ selector: '[generic]' })
export class GenericInput {
  @Input({ transform: generic }) generic = ''
}

@Directive({ selector: '[overloaded]' })
export class OverloadedInput {
  @Input({ transform: overloaded }) overloaded = ''
}

@Directive({ selector: '[rest]' })
export class RestInput {
  @Input({ transform: rest }) rest = ''
}

@Directive({ selector: '[untyped]' })
export class UntypedInput {
  @Input({ transform: untyped }) untyped = ''
}

@Directive({ selector: '[nothing]' })
export class NothingInput {
  @Input({ transform: nothing }) nothing = ''
}

@Directive({ selector: '[arrow]' })
export class ArrowInput {
  @Input({ transform: arrow }) arrow = ''
}

@Directive({ selector: '[alias]' })
export class AliasInput {
  @Input({ transform: alias }) alias = ''
}

@Directive({ selector: '[text]' })
export class TextInput {
  // @ts-ignore It is no function.
  @Input({ transform: text }) text = ''
}

@Directive({ selector: '[method]' })
export class MethodInput {
  @Input({ transform: Tools.read }) method = ''
}

@Directive({ selector: '[namespace]' })
export class NamespaceInput {
  @Input({ transform: functions.fromHidden }) namespace = ''
}

@Component({
  selector: 'app-root',
  imports: [
    ShownInput,
    NothingInput,
    ArrowInput,
    AliasInput,
    MethodInput,
    TextInput,
    GenericInput,
  ],
  template: `
    <p [shown]="1" [nothing]="1" [arrow]="1" [alias]="1" [method]="1"></p>
    <p [text]="1" [generic]="1"></p>
  `,
})
export class App {}

@Directive({
  selector: '[listed]',
  inputs: [{ name: 'hidden', transform: fromHidden }],
})
export class ListedInput {
  hidden = ''
}

@Directive({
  selector: '[listedNamespace]',
  inputs: ['first', { name: 'shown', transform: functions.fromShown }],
})
export class ListedNamespaceInput {
  first = ''
  shown = ''
}

@Directive({
  selector: '[listedText]',
  // @ts-ignore It is no function.
  inputs: ['first', { name: 'text', transform: text }],
})
export class ListedTextInput {
  first = ''
  text = ''
}
