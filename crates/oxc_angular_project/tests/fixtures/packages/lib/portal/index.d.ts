import * as i0 from '@angular/core';

/** `lib/dialog` does not export it. */
export declare class PortalOutlet {
  portal: string;
  static ɵdir: i0.ɵɵDirectiveDeclaration<PortalOutlet, "[libPortalOutlet]", never, { "portal": "libPortalOutlet"; }, {}, never, never, true, never>;
}
/** `lib/dialog` does not export it. */
export declare class PortalPipe {
  transform(value: string): string;
  static ɵpipe: i0.ɵɵPipeDeclaration<PortalPipe, "portal", true>;
}
export declare class PortalModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<PortalModule, never, [typeof PortalOutlet, typeof PortalPipe], [typeof PortalOutlet, typeof PortalPipe]>;
}
/** `lib/dialog` exports it by another name. */
export declare class Overlay {
  overlay: string;
  static ɵdir: i0.ɵɵDirectiveDeclaration<Overlay, "[libOverlay]", never, { "overlay": "libOverlay"; }, {}, never, never, true, never>;
}
/** `lib/dialog` does not export it. */
export declare class OverlayOrigin {
  static ɵdir: i0.ɵɵDirectiveDeclaration<OverlayOrigin, "[libOverlayOrigin]", never, {}, {}, never, never, true, never>;
}
export declare class OverlayModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<OverlayModule, never, [typeof Overlay, typeof OverlayOrigin], [typeof Overlay, typeof OverlayOrigin]>;
}
