import { Component, Directive } from '@angular/core';

import * as assigned from './assigned';
import assignedDefault from './assigned';
import * as Known from './assigned_class';
import * as library from './assigned_namespace';
import { Kind } from './assigned_namespace';
import * as missing from './missing';
import { version as ofMissing } from './missing';
import * as plain from './plain';
import plainDefault, { version } from './plain';
import * as script from './script';
import * as through from './through_none';

/**
 * A module that is not there for the type checker: there is no file, or it is JavaScript without
 * types, or a file without an import and export. Nothing is known of all of it.
 */
@Component({ selector: 'a-1', template: '{{ one }}', host: { a: plain.version } })
export class PlainHost {}
@Component({ selector: 'a-2', template: '{{ one }}', host: { a: version, b: plainDefault } })
export class NamedHost {}
@Component({ selector: 'a-3', template: '{{ one }}', host: { a: missing.version, b: ofMissing } })
export class MissingHost {}
@Component({ selector: 'a-4', template: '{{ one }}', host: { a: (script as any).inScript } })
export class ScriptHost {}
@Component({ selector: 'a-5', template: '{{ one }}', host: { a: plain, b: missing, c: script } })
export class WholeHost {}
@Component({ selector: 'a-6', template: '{{ one }}', host: through.HOST })
export class ObjectHost {}
@Component({
  selector: 'a-7',
  template: '{{ one }}',
  host: { a: through.PLAIN, b: through.OF_MISSING, c: through.SCRIPT },
})
export class ConstantHost {}
/** `undefined` for a name that a file exports and that leads nowhere. */
@Component({ selector: 'a-8', template: '{{ one }}', host: { a: through.version } })
export class ExportedHost {}
@Component({ selector: 'a-9', template: '{{ one }}', host: { a: through.plain } })
export class NamespaceHost {}

@Directive({ selector: plain.version })
export class PlainMember {}
@Directive({ selector: plain as any })
export class Plain {}
@Directive({ selector: missing.version })
export class MissingMember {}
@Directive({ selector: script as any })
export class Script {}
@Directive({ selector: through.PLAIN })
export class Constant {}
@Directive({ selector: through.script as any })
export class ExportedScript {}
@Directive({ selector: { ...plain }.version })
export class Spread {}

/** All of a file with an `export =` is what that names. */
@Component({ selector: 'b-1', template: '{{ one }}', host: { a: assigned as any } })
export class AssignedHost {}
@Component({ selector: 'b-2', template: '{{ one }}', host: { a: assigned.version } })
export class AssignedMemberHost {}
@Component({ selector: 'b-3', template: '{{ one }}', host: { a: through.OF_ASSIGNED } })
export class AssignedConstantHost {}
@Directive({ selector: assigned as any })
export class Assigned {}
@Directive({ selector: assigned.version })
export class AssignedMember {}
@Directive({ selector: assignedDefault as any })
export class AssignedDefault {}
@Directive({ selector: through.ASSIGNED as any })
export class AssignedConstant {}
@Directive({ selector: through.assigned as any })
export class AssignedExport {}
@Directive({ selector: Known.of })
export class ClassMember {}
@Directive({ selector: through.Known.of })
export class ClassExport {}
@Directive({ selector: library as any })
export class Namespace {}
@Directive({ selector: library.version })
export class NamespaceMember {}
@Directive({ selector: library.Known.of })
export class NamespaceClass {}
@Directive({ selector: `[${Kind.First}]` })
export class NamespaceEnum {}
