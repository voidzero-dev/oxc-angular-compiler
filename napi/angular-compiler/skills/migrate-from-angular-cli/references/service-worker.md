# Service worker

`provideServiceWorker()`, the manifest and `public/` stay as they are. Vite does not write `ngsw.json` and the
worker, so a script does it after the build. The app then starts offline as that of the CLI.

1. **Change `ngsw-config.json`.** `ng add @angular/pwa` lists `"/*.css"` and `"/*.js"`. Vite writes these files to
   `assets/`, so write `"/assets/*.css"` and `"/assets/*.js"`. If you forget it, there is no error: the worker is
   registered, and offline the page is empty.
2. **Write `ngsw.mjs`** with the output folder and the base path of the app:

   ```javascript
   // What `"serviceWorker": "ngsw-config.json"` in angular.json does, after `vite build`
   import { execFileSync } from 'node:child_process'
   import { copyFileSync } from 'node:fs'

   const outDir = 'dist/pwa/browser'
   const baseHref = '/'
   const from = 'node_modules/@angular/service-worker'

   execFileSync(
     process.execPath,
     [`${from}/ngsw-config.js`, outDir, 'ngsw-config.json', baseHref],
     { stdio: 'inherit' },
   )
   copyFileSync(`${from}/ngsw-worker.js`, `${outDir}/ngsw-worker.js`)
   // To remove the worker of an old version from the browsers of the users
   copyFileSync(`${from}/safety-worker.js`, `${outDir}/safety-worker.js`)
   copyFileSync(`${from}/safety-worker.js`, `${outDir}/worker-basic.min.js`)
   ```

3. **`"build": "vite build && node ngsw.mjs"`.** Nothing may change the files in the output folder after it: the
   worker compares their hashes.

- With a base path, `baseHref` is `/shop/`. Without it the worker does not work offline.
- With SSR, set `"index": "/index.csr.html"` in `ngsw-config.json`. The CLI does that by itself. Without it, the
  worker answers every URL with the prerendered home page first.
- With several locales, run the script for each folder, with `/<path>/` as `baseHref`.
- In dev the worker is off (`enabled: !isDevMode()`), as with the CLI.

## Check

Serve the output folder with a static server or `npx vite preview`, open the page in a browser, and wait some
seconds. `/ngsw/state` has to say `Driver state: NORMAL`. **Stop the server**, and load the start page and a lazy route
again: both have to work.

The users of the old version get the new one as with any deployment, on their second visit, if `ngsw.json` and
`ngsw-worker.js` have the same URLs as before. Never deploy without step 3 while they have the old worker. To get rid
of the worker for good, deploy `safety-worker.js` with the name `ngsw-worker.js`.
