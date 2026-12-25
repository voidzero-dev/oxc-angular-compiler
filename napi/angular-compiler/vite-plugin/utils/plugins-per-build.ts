import { randomUUID } from 'node:crypto'

import type { Environment, Plugin, ResolvedConfig } from 'vite'

/**
 * The plugins of `create`, for a config that any number of builds may use, also at the same time.
 *
 * State belongs to a build, but a plugin object belongs to a config, and one config, or the plugins
 * in it, can be of many builds: tsdown gives the plugins of a workspace to all its packages, and
 * builds them in parallel, in each format; Rolldown takes a list of configs; Vite takes the same
 * object for several servers, and resolves it again for each environment of an app build. So what
 * this returns has no state, and each build gets plugins of its own from `create`:
 *
 * - Rolldown (tsdown) builds with the plugins that the hook `options` returns. That hook puts the
 *   build's own in the place of these.
 * - Vite has no such hook, but each hook is for a server or an environment, which have the resolved
 *   config. Each resolved config has plugins of its own, whose hooks the ones of these call.
 *
 * Hooks that are called for neither (by hand) are for the build that started last.
 *
 * `tsdownConfig` is what the hook `tsdownConfigResolved` was called with for all builds of these.
 */
export function pluginsPerBuild(create: () => Plugin[], tsdownConfig?: TsdownConfig): Plugin[] {
  const id = {}
  const start = (): Plugin[] => {
    const build = create()
    for (const [index, plugin] of build.entries()) {
      Object.assign(plugin, { [ORIGIN]: { id, index, build } satisfies Origin })
      if (tsdownConfig) (plugin as TsdownPlugin).tsdownConfigResolved?.(tsdownConfig)
    }
    return build
  }

  /** The build that started last. The first one also tells what the plugins are. */
  let current = start()
  let isUsed = false
  function next(): Plugin[] {
    if (isUsed) current = start()
    isUsed = true
    return current
  }

  /** By resolved config, and by what the config has until then (`CONFIG_KEY`). */
  const builds = new WeakMap<object, Plugin[]>()
  /** On the argument of the `config` hooks, a copy of which the `configEnvironment` hooks get. */
  const CONFIGURING = Symbol('oxc-angular:configuring')
  let hasConfigured = false

  /** Configs of tsdown that have plugins of their own. */
  const replaced = new WeakSet<object>()

  function call(build: Plugin[], index: number, name: string, context: unknown, args: unknown[]) {
    return handlerOf(build[index]![name as keyof Plugin])?.apply(context, args)
  }

  /** `list` with the plugins of `own` for the ones that are these, or copies of them. */
  function withOwn(list: unknown[], own: Plugin[]): unknown[] {
    return list.map((plugin) => {
      const origin = originOf(plugin)
      if (origin?.id !== id || origin.build) return plugin
      const from = plugins[origin.index]!
      const to = own[origin.index]!
      return plugin === from ? to : replaceHooks(plugin as Plugin, from, to)
    })
  }

  // The hooks that find out which build it is. All others are for one that has started.
  const hooks: Record<string, (index: number) => Hook> = {
    config: (index) =>
      function (config, env: { [CONFIGURING]?: { build: Plugin[]; done: Set<number> } }) {
        let configuring = env?.[CONFIGURING]
        const isNew = !configuring || configuring.done.has(index)
        if (!configuring || isNew) {
          hasConfigured = true
          configuring = { build: next(), done: new Set() }
          if (env) env[CONFIGURING] = configuring
        }
        configuring.done.add(index)
        const result = call(configuring.build, index, 'config', this, [config, env])
        if (!isNew) return result
        const token = {}
        builds.set(token, configuring.build)
        const withToken = (own: object | null | void) => ({
          ...own,
          [`${CONFIG_KEY}${randomUUID()}`]: token,
        })
        return result instanceof Promise ? result.then(withToken) : withToken(result as object)
      },

    configEnvironment: (index) =>
      function (...args) {
        const build = args[2]?.[CONFIGURING]?.build ?? current
        return call(build, index, 'configEnvironment', this, args)
      },

    configResolved: (index) =>
      function (config: ResolvedConfig) {
        let build = builds.get(config)
        if (!build) {
          // A worker's config has what the app's has, before its own.
          const token = Object.entries(config).findLast(
            ([key, value]) => key.startsWith(CONFIG_KEY) && builds.has(value as object),
          )?.[1]
          // Without one, the hook `config` was not called for this config: these plugins are in
          // `rolldownOptions`, or Vite gave the ones of a builder's config to its environments
          // (`builder.sharedPlugins`).
          build = token ? builds.get(token as object)! : hasConfigured ? current : next()
          builds.set(config, build)
        }
        current = build
        // One object for all environments of a builder: they get the ones of its config.
        if (build[index]!.sharedDuringBuild && config.command === 'build') {
          const list = config.plugins as unknown[]
          const at = list.findIndex(
            (plugin) => originOf(plugin)?.id === id && originOf(plugin)?.index === index,
          )
          if (at >= 0) list.splice(at, 1, ...withOwn([list[at]], build))
        }
        return call(build, index, 'configResolved', this, [config])
      },

    options: (index) =>
      async function (inputOptions: { plugins?: unknown }) {
        const own = environmentBuild(this)
        if (own) return call(own, index, 'options', this, [inputOptions])
        const list = await flatten(inputOptions.plugins)
        // Another of these plugins has replaced them.
        let build = list.map(originOf).find((origin) => origin?.id === id && origin.build)?.build
        const isNew = !build && list.some((plugin) => originOf(plugin)?.id === id)
        if (isNew) {
          build = next()
          inputOptions = { ...inputOptions, plugins: withOwn(list, build) }
        }
        const result = await call(build ?? current, index, 'options', this, [inputOptions])
        return result ?? (isNew ? inputOptions : undefined)
      },

    // The configs of the formats have the same plugins, and each says other things about its
    // builds, which start later.
    tsdownConfigResolved: (index) =>
      async function (config: TsdownConfig) {
        const list = await flatten(config.plugins)
        const isOwn = (plugin: unknown) => originOf(plugin)?.id === id
        if (list.some(isOwn)) {
          config.plugins = withOwn(list, pluginsPerBuild(create, config))
          replaced.add(config)
        } else if (!replaced.has(config)) {
          call(current, index, 'tsdownConfigResolved', this, [config])
        }
      },
  }

  function environmentBuild(context: unknown): Plugin[] | undefined {
    const { environment } = (context ?? {}) as { environment?: Environment }
    // Tests hand the hooks a partial environment.
    const config = environment?.getTopLevelConfig?.()
    return config && builds.get(config)
  }

  const plugins = current.map((plugin, index) => {
    const shared = { ...plugin, [ORIGIN]: { id, index } satisfies Origin }
    for (const [name, hook] of Object.entries(plugin)) {
      // Vite asks it before the build has started.
      if (name === 'apply' || !handlerOf(hook)) continue
      const own: Hook = function (...args) {
        const config = CONFIG_OF_ARGUMENTS[name]?.(...args)
        const build = environmentBuild(this) ?? (config && builds.get(config)) ?? current
        return call(build, index, name, this, args)
      }
      Object.assign(shared, { [name]: withHandler(hook, hooks[name]?.(index) ?? own) })
    }
    // A config may have only one of these plugins.
    shared.options ??= hooks.options!(index) as Plugin['options']
    return shared
  })
  return plugins
}

type Hook = (this: unknown, ...args: any[]) => unknown

/** What tsdown calls (Vite and Rolldown ignore it): once per format, before its builds. */
interface TsdownPlugin extends Plugin {
  tsdownConfigResolved?: (config: TsdownConfig) => void
}
interface TsdownConfig {
  plugins?: unknown
}

/** On each plugin, and so on a copy of it (`{ ...plugin }`): where it is from. */
const ORIGIN = Symbol('oxc-angular:origin')
interface Origin {
  /** Of one call of `pluginsPerBuild`. */
  id: object
  index: number
  /** Unset for the ones that a config has. */
  build?: Plugin[]
}
const originOf = (plugin: unknown): Origin | undefined =>
  (plugin as { [ORIGIN]?: Origin } | null | undefined)?.[ORIGIN]

/** The key of what a config has from the hook `config` until it is resolved. */
const CONFIG_KEY = '@oxc-angular/vite:'

/** The resolved config in what a hook of Vite is called with, when it has no environment. */
const CONFIG_OF_ARGUMENTS: Record<string, (...args: any[]) => object | undefined> = {
  configureServer: (server) => server.config,
  configurePreviewServer: (server) => server.config,
  handleHotUpdate: ({ server }) => server.config,
  // Only in a dev server: that of a build has an environment.
  transformIndexHtml: (_html, context) => context?.server?.config,
  buildApp: (builder) => builder.config,
  configureVitest: ({ project }) => project?.vite?.config,
}

/** The function of a hook, which may be an object with a filter and an order. */
function handlerOf(hook: unknown): Hook | undefined {
  if (typeof hook === 'function') return hook as Hook
  const handler = (hook as { handler?: unknown } | null | undefined)?.handler
  return typeof handler === 'function' ? (handler as Hook) : undefined
}

const withHandler = (hook: unknown, handler: Hook): unknown =>
  typeof hook === 'function' ? handler : { ...(hook as object), handler }

/** `plugin`, a copy of `from` with changes of its own, as a copy of `to`. */
function replaceHooks(plugin: Plugin, from: Plugin, to: Plugin): Plugin {
  const copy: Plugin & { [ORIGIN]?: Origin } = { ...plugin, [ORIGIN]: originOf(to) }
  for (const [name, hook] of Object.entries(plugin)) {
    const handler = handlerOf(hook)
    const key = name as keyof Plugin
    if (!handler || handler !== handlerOf(from[key])) continue
    const own = handlerOf(to[key])
    if (own) Object.assign(copy, { [name]: withHandler(hook, own) })
    else delete copy[key]
  }
  return copy
}

/** The items of a `plugins` option, as Rolldown reads it. */
async function flatten(plugins: unknown): Promise<unknown[]> {
  const list = await plugins
  if (Array.isArray(list)) return (await Promise.all(list.map(flatten))).flat()
  return list ? [list] : []
}
