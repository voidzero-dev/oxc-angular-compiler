import type { StyleTargets } from '#binding'
import type { CSSOptions, ResolvedConfig } from 'vite'

/** The browsers each ECMAScript version stands for in a target (Vite's `esMap`). */
const ES_BROWSERS: Record<string, string[]> = {
  2015: ['chrome49', 'edge13', 'safari10', 'ios10', 'firefox44', 'opera36'],
  2016: ['chrome50', 'edge13', 'safari10', 'ios10', 'firefox43', 'opera37'],
  2017: ['chrome58', 'edge15', 'safari11', 'ios11', 'firefox52', 'opera45'],
  2018: ['chrome63', 'edge79', 'safari12', 'ios12', 'firefox58', 'opera50'],
  2019: ['chrome73', 'edge79', 'safari12.1', 'ios12.1', 'firefox64', 'opera60'],
  2020: ['chrome80', 'edge80', 'safari14.1', 'ios14.5', 'firefox80', 'opera67'],
  2021: ['chrome85', 'edge85', 'safari14.1', 'ios14.5', 'firefox80', 'opera71'],
  2022: ['chrome94', 'edge94', 'safari16.4', 'ios16.4', 'firefox93', 'opera80'],
  2023: ['chrome110', 'edge110', 'safari16.4', 'ios16.4', 'firefox146', 'opera96'],
  2024: ['chrome119', 'edge119', 'safari17.4', 'ios17.4', 'firefox145', 'opera105'],
  2025: ['chrome136', 'edge136', 'safari26.0', 'ios26.0', 'firefox138', 'opera121'],
}

/** esbuild's names of the browsers Lightning CSS has data for. */
const BROWSERS: Record<string, keyof StyleTargets> = {
  chrome: 'chrome',
  edge: 'edge',
  firefox: 'firefox',
  ie: 'ie',
  ios: 'ios_saf',
  opera: 'opera',
  safari: 'safari',
}

/** `Features.LightDark` of Lightning CSS. */
const LIGHT_DARK = 1 << 20

/**
 * What to add to the `css.lightningcss` of the user, so that `light-dark()` stays as it is, as in
 * the Angular CLI. For older browsers, such as those of Vite's default `build.cssTarget`, Lightning
 * CSS replaces it by variables that only follow a `color-scheme` of the same stylesheet: a dark mode
 * that the app switches on stays light, and without a `color-scheme` there, both colours are lost.
 */
export function lightningCssOptions(
  options?: CSSOptions['lightningcss'],
): CSSOptions['lightningcss'] {
  const isSet = options?.include !== undefined || options?.exclude !== undefined
  return isSet ? undefined : { exclude: LIGHT_DARK }
}

/**
 * `build.cssTarget` as Lightning CSS targets, the way Vite converts it for the CSS it minifies
 * itself (its `convertTargets` is not exported). An entry that names no browser is left out: Vite
 * reports the unknown ones.
 */
export function styleTargets(
  cssTarget: ResolvedConfig['build']['cssTarget'],
): StyleTargets | undefined {
  if (!cssTarget) {
    return undefined
  }
  const targets: StyleTargets = {}
  for (const target of [cssTarget].flat()) {
    const year = /es(6|\d{4})/.exec(target)?.[1]
    const entries = year ? (ES_BROWSERS[year === '6' ? '2015' : year] ?? []) : [target]
    for (const entry of entries) {
      const [, name, major, minor = '0'] = /^([a-z]+)(\d+)(?:\.(\d+))?/.exec(entry) ?? []
      const browser = name && Object.hasOwn(BROWSERS, name) ? BROWSERS[name] : undefined
      if (!browser) {
        continue
      }
      const version = (Number(major) << 16) | (Number(minor) << 8)
      targets[browser] = Math.min(version, targets[browser] ?? version)
    }
  }
  return Object.keys(targets).length > 0 ? targets : undefined
}
