import type { Environment, Plugin } from 'vite'

import { readsSourcemap } from './utils/sourcemap.js'

/**
 * Keeps the modules that `StyleAssets` imports (`logo.png?url`) out of source maps.
 *
 * Vite makes their code itself, so there is no source to show. For an emitted file, it has an id
 * that Rolldown makes of the order in which the files were loaded, so that two builds of the same
 * sources had different source maps. That goes for each import with this query, also in the code of
 * the app.
 */
export function styleAssetsPlugin(): Plugin {
  return {
    name: '@oxc-angular/vite-style-assets',
    apply: 'build',
    applyToEnvironment: (environment) =>
      readsSourcemap({ environment: environment as Environment }),
    transform: {
      filter: { id: /\?(?:no-inline&)?url$/ },
      handler: (code) => ({ code, map: { mappings: '' } }),
    },
  }
}
