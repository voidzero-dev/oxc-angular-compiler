import * as i0 from '@angular/core';

/** The metadata of the oldest format: names only, and nothing after the queries. */
export declare abstract class TreeBase {
  indent: number;
  expandedChange: i0.EventEmitter<boolean>;
  static ɵdir: i0.ɵɵDirectiveDeclaration<TreeBase, never, never, { "indent": "indent"; }, { "expandedChange": "expandedChange"; }, never>;
}
export declare class TreeNode<T = any> extends TreeBase {
  node: T;
  protected select(): void;
  toggle(): void;
  static ɵcmp: i0.ɵɵComponentDeclaration<TreeNode<any>, "lib-tree-node", never, { "node": "treeNode"; }, {}, never, never>;
}
/** Its base class has no metadata of its own. */
declare class Plain {
  plain: string;
}
export declare class LegacyRow extends Plain {
  static ɵdir: i0.ɵɵDirectiveDeclaration<LegacyRow, "tr[libRow]", never, { "index": "index"; }, {}, never>;
}
export declare class TreeModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<TreeModule, [typeof TreeNode], never, [typeof TreeNode]>;
}
