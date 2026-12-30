import type { Plugin, PluginOption } from 'vite'
import { describe, expect, it } from 'vitest'

import { angular } from '../vite-plugin/index.js'
import type { PluginOptions } from '../vite-plugin/index.js'

const SOURCE = `
  import { Component } from '@angular/core';

  @Component({
    selector: 'app-root',
    template: '<div i18n>  Hello   {{ name }} </div>',
  })
  export class AppComponent { name = '' }
`

/** The id of the message in the plugin's output. */
async function messageId(options: PluginOptions): Promise<string | undefined> {
  const plugin = (angular(options) as PluginOption[]).find(
    (candidate): candidate is Plugin =>
      !!candidate && 'name' in candidate && candidate.name === '@oxc-angular/vite',
  )
  if (!plugin?.transform || typeof plugin.transform === 'function') {
    throw new Error('Expected plugin transform handler')
  }
  const context = {
    error(message: string) {
      throw new Error(message)
    },
    warn() {},
  }
  const result = await plugin.transform.handler.call(
    context as any,
    SOURCE,
    'app.component.ts',
    {} as any,
  )
  if (!result || typeof result !== 'object' || !('code' in result)) {
    throw new Error('Expected transform result with code')
  }
  return /const MSG_EXTERNAL_(\d+)/.exec(result.code as string)?.[1]
}

describe('@oxc-angular/vite i18nPreserveWhitespaceForLegacyExtraction (ngtsc parity)', () => {
  it('computes message ids on the template as written by default', async () => {
    expect(await messageId({})).toBe('4356783700173884889')
  })

  it('leaves insignificant whitespace out of the ids when it is false', async () => {
    expect(await messageId({ i18nPreserveWhitespaceForLegacyExtraction: false })).toBe(
      '8746503522959030486',
    )
  })
})
