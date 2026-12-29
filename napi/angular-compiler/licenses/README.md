# Code of other projects

`@oxc-angular/vite` and the `@oxc-angular/binding-*` packages are under the MIT license, whose text is
in the file `LICENSE` of each package. They also have code of these projects in them.

## Angular and parse5

- All packages: ports of parts of `@angular/compiler`, `@angular/compiler-cli` and the Angular CLI.
- `@oxc-angular/vite`: `dist/html-body-tag.js` is a port of parts of parse5 and parse5-sax-parser.

Both are under the MIT license:

```
Copyright (c) 2010-2026 Google LLC. https://angular.dev/license
Copyright (c) 2013-2019 Ivan Nikulin (ifaaan@gmail.com, https://github.com/inikulin)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## TypeScript and tsrs

Both are under the Apache License 2.0, whose text is in `tsrs/LICENSE`.

- TypeScript, Copyright (c) Microsoft Corporation. The code was changed:
  - `@oxc-angular/vite`: `dist/utils/tsconfig.js` has a port of parts of its `moduleNameResolver.ts`.
  - `@oxc-angular/binding-*`: ports of parts of its binder, checker and printer, and of its `program.ts`
    and `watch.ts`.
- tsrs, the type checker in `@oxc-angular/binding-*`. Its notices are in `tsrs/NOTICE`.

## Rust crates under the Mozilla Public License 2.0

The `@oxc-angular/binding-*` packages contain these crates as they were published. Their license is at
https://mozilla.org/MPL/2.0/, and their source code is at:

- https://crates.io/crates/cssparser
- https://crates.io/crates/cssparser-color
- https://crates.io/crates/dtoa-short
- https://crates.io/crates/lightningcss
- https://crates.io/crates/parcel_selectors

## Versions, and other Rust crates

The `@oxc-angular/binding-*` packages also contain crates under the MIT, Apache 2.0, BSD, ISC, Unicode,
Zlib and Boost licenses. `Cargo.lock` in the
[repository](https://github.com/voidzero-dev/oxc-angular-compiler) has the names and versions of all crates.
