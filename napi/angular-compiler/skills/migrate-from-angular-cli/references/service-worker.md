# Service worker

`provideServiceWorker()`, the manifest and `public/` stay as they are. Vite does not write `ngsw.json` and the worker,
so a script does it after the build. The app then starts offline as that of the CLI.

1. **Add the names of Vite to `ngsw-config.json`**, next to the old ones, which `ng build` still needs. A name without
   a file gives no error, neither now nor later: the worker is registered, and offline the page is empty.

   - `ng add @angular/pwa` lists `"/*.css"` and `"/*.js"`. Add `"/assets/*.css"` and `"/assets/*.js"`.
   - If only the first files are in the `prefetch` group, such as `"/main*.js"` and `"/styles*.css"`, add
     `"/assets/index-*.js"`, `"/assets/index-*.css"` and `"/assets/rolldown-runtime-*.js"` to it, and `"/assets/*.js"`
     to the `lazy` group. Vite must not split the first files then: set [`codeSplitting`](angular-json.md#output).

2. **Write `ngsw.mjs`** with the output folder and the base path of the app, or of each locale:

   ```javascript
   // What `"serviceWorker": "ngsw-config.json"` in angular.json does, after `vite build`
   import { execFileSync } from 'node:child_process'
   import { copyFileSync, readFileSync, writeFileSync } from 'node:fs'

   // With locales: { 'dist/pwa/browser/en-US': '/en-US/', 'dist/pwa/browser/de': '/de/' }
   const outputs = { 'dist/pwa/browser': '/' }
   // With SSR: 'index.csr.html'
   const index = 'index.html'
   const from = 'node_modules/@angular/service-worker'

   for (const [outDir, baseHref] of Object.entries(outputs)) {
     execFileSync(
       process.execPath,
       [`${from}/ngsw-config.js`, outDir, 'ngsw-config.json', baseHref],
       { stdio: 'inherit' },
     )
     // As the CLI does: the page of the build, whatever `index` in ngsw-config.json says
     const manifest = JSON.parse(readFileSync(`${outDir}/ngsw.json`, 'utf8'))
     writeFileSync(`${outDir}/ngsw.json`, JSON.stringify({ ...manifest, index: baseHref + index }))
     copyFileSync(`${from}/ngsw-worker.js`, `${outDir}/ngsw-worker.js`)
     // To remove the worker of an old version from the browsers of the users
     copyFileSync(`${from}/safety-worker.js`, `${outDir}/safety-worker.js`)
     copyFileSync(`${from}/safety-worker.js`, `${outDir}/worker-basic.min.js`)
   }
   ```

3. **`"build": "vite build && node ngsw.mjs"`**, or with `node build-locales.mjs` in front. Nothing may change the
   files in the output folder after it: the worker compares their hashes.

- With a base path, `baseHref` is `/shop/`. Without it the worker does not work offline.
- In dev there is no worker, as with the CLI. An app that registers it there too, without `enabled: !isDevMode()`,
  gets an error in the console.

## Check

Serve the output folder with a static server or `npx vite preview`, with SSR start the server of the build. Open the
page in a browser, and wait some seconds. `ngsw/state` below the base path has to say `Driver state: NORMAL`. **Stop
the server**, and load the start page and a lazy route again: both have to work.

The users of the old version get the new one as with any deployment, on their second visit, if `ngsw.json` and
`ngsw-worker.js` have the same URLs as before. Never deploy without step 3 while they have the old worker. To get rid
of the worker for good, deploy `safety-worker.js` with the name `ngsw-worker.js`.
