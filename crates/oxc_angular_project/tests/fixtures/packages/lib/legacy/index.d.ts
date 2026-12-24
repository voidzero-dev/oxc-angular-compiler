import * as i0 from '@angular/core';
import { TreeBase } from 'lib';
import { Nowhere } from './nowhere';

/** Not exported by this entry point, but by the module that is. */
declare class Hidden {
  value: string;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Hidden, "[libHidden]", never, { "value": "value"; }, {}, never>;
}
export declare class Panel extends TreeBase {
  title: string;
  static ngAcceptInputType_title: string | number;
  static ɵcmp: i0.ɵɵComponentDeclaration<Panel, "lib-panel", ["panel"], { "title": "title"; }, {}, never, never, false, never>;
}
export declare class Missing {}
export declare class LegacyModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<LegacyModule, [typeof Hidden, typeof Panel], never, [typeof Hidden, typeof Panel]>;
}
/** One of its exports is not a class that can be read. */
export declare class BrokenModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<BrokenModule, never, never, [typeof Panel, typeof Missing]>;
}
/** The second of its exports is not found. */
export declare class IncompleteExports {
  static ɵmod: i0.ɵɵNgModuleDeclaration<IncompleteExports, never, never, [typeof Panel, typeof Nowhere]>;
}
/** What it declares and imports is not found, but its exports are. */
export declare class IncompleteDeclarations {
  static ɵmod: i0.ɵɵNgModuleDeclaration<IncompleteDeclarations, [typeof Panel, typeof Nowhere], [typeof Nowhere], [typeof Panel]>;
}
/** Its only host directive is not found, so it has none. */
export declare class MissingHosts {
  static ɵdir: i0.ɵɵDirectiveDeclaration<MissingHosts, "[libMissing]", never, {}, {}, never, never, true, [{ directive: typeof Nowhere; inputs: {}; outputs: {}; }]>;
}
/** One of its host directives is not found. */
export declare class IncompleteHosts {
  static ɵdir: i0.ɵɵDirectiveDeclaration<IncompleteHosts, "[libIncomplete]", never, {}, {}, never, never, true, [{ directive: typeof Hidden; inputs: {}; outputs: {}; }, { directive: typeof Nowhere; inputs: {}; outputs: {}; }]>;
}
declare const _default: typeof Panel;
export default _default;

/** What a declaration file that is made of many has for each of them. */
declare namespace i1 {
  export { Panel, Rolled as Renamed };
}
export declare class Rolled {
  rolled: string;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Rolled, "[libRolled]", never, { "rolled": "libRolled"; }, {}, never, never, false, never>;
}
export declare class RolledModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<RolledModule, [typeof i1.Renamed], never, [typeof i1.Renamed, typeof i1.Panel]>;
}
