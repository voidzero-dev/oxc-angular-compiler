import { Component, Directive, NgModule } from "@angular/core";
import * as i0 from "@angular/core";
export class D {
	static ɵfac = function D_Factory(__ngFactoryType__) {
		return new (__ngFactoryType__ || D)();
	};
	static ɵdir = /*@__PURE__*/ i0.ɵɵdefineDirective({
		type: D,
		selectors: [[
			"",
			"d",
			""
		]],
		standalone: false
	});
}
(() => {
	(typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(D, [{
		type: Directive,
		args: [{
			selector: "[d]",
			standalone: false
		}]
	}], null, null);
})();
export class C {
	static ɵfac = function C_Factory(__ngFactoryType__) {
		return new (__ngFactoryType__ || C)();
	};
	static ɵcmp = /*@__PURE__*/ i0.ɵɵdefineComponent({
		type: C,
		selectors: [["c"]],
		standalone: false,
		decls: 1,
		vars: 0,
		consts: [["d", ""]],
		template: function C_Template(rf, ctx) {
			if (rf & 1) {
				i0.ɵɵelement(0, "i", 0);
			}
		},
		dependencies: i0.ɵɵgetComponentDepsFactory(C),
		encapsulation: 2
	});
}
(() => {
	(typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(C, [{
		type: Component,
		args: [{
			selector: "c",
			template: "<i d></i>",
			standalone: false
		}]
	}], null, null);
})();
(() => {
	(typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassDebugInfo(C, {
		className: "C",
		filePath: "/x/a.ts",
		lineNumber: 4
	});
})();
export class M {
	static ɵfac = function M_Factory(__ngFactoryType__) {
		return new (__ngFactoryType__ || M)();
	};
	static ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({ type: M });
	static ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({});
}
(() => {
	(typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(M, [{
		type: NgModule,
		args: [{ declarations: [C, D] }]
	}], null, null);
})();
(function() {
	i0.ɵɵsetNgModuleScope(M, { declarations: [C, D] });
})();
