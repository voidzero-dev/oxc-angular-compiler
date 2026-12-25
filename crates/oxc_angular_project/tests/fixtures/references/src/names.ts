import { Component } from '@angular/core';

@Component({ selector: 'app-names', template: '' })
class Names {}
@Component({ selector: 'app-returned', template: '' })
class Returned {}

export { Names as Exported };
export function viaFunction() {
  return Returned;
}
