import type { Plugin } from 'vite'

import { decodeAttributeValue, findNonce } from './critical-css.js'
import { forEachStartTag } from './html-body-tag.js'

/** An attribute value as parse5 writes it between double quotes. */
export function escapeAttribute(value: string): string {
  return value.replaceAll('&', '&amp;').replaceAll('\u00a0', '&nbsp;').replaceAll('"', '&quot;')
}

/**
 * `html` with the page's `ngCspNonce` as the `nonce` of each script, style, stylesheet link and
 * module preload that has none, as the `addNonce` of the Angular CLI (@angular/build
 * src/utils/index-file/nonce.ts) adds it. The CLI writes the other tags of such a page again,
 * too; here only the attributes and line endings change.
 */
export function addNonce(html: string): string {
  // As parse5 reads it.
  const text = html.replace(/\r\n?/g, '\n')
  const nonce = findNonce(text)
  if (nonce === undefined) return html
  const attribute = ` nonce="${escapeAttribute(nonce)}"`
  let result = ''
  let end = 0
  forEachStartTag(text, ({ name, attrs, attrsEnd }) => {
    if (attrs.has('nonce')) return
    if (name === 'link') {
      const rels = decodeAttributeValue(attrs.get('rel') ?? '')
        .toLowerCase()
        .split(/\s+/)
      if (!rels.includes('stylesheet') && !rels.includes('modulepreload')) return
    } else if (name !== 'script' && name !== 'style') {
      return
    }
    result += text.slice(end, attrsEnd) + attribute
    end = attrsEnd
  })
  return result + text.slice(end)
}

/**
 * Lets a page with `ngCspNonce` load under a CSP with that nonce. Angular gives it to the styles
 * it adds itself; the Angular CLI gives it to the tags of `index.html`, its own ones included.
 */
export function cspNoncePlugin(): Plugin {
  let hasNonce = false
  return {
    name: '@oxc-angular/vite-csp-nonce',
    // After the plugins that add tags.
    enforce: 'post',
    configResolved(config) {
      // Vite adds that one, to the same tags.
      hasNonce = config.html?.cspNonce !== undefined
    },
    transformIndexHtml: {
      order: 'post',
      handler: (html) => (hasNonce ? html : addNonce(html)),
    },
  }
}
