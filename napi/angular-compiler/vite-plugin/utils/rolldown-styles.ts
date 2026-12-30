import {
  BuildEnvironment,
  DevEnvironment,
  resolveConfig,
  type Plugin,
  type ResolvedConfig,
  type Rolldown,
} from 'vite'

import { lightningCssOptions } from './css-target.js'
import { renewStyleImports } from './style-imports.js'

/**
 * Whether another copy of Vite than the one that this package imports made `environment`: a
 * workspace can have two, and a package that is linked has its own.
 */
export function isOfOtherVite(
  environment: Rolldown.PluginContext['environment'] | undefined,
): boolean {
  // Tests hand the hooks a partial environment, without a mode.
  return (
    (environment?.mode === 'build' && !(environment instanceof BuildEnvironment)) ||
    (environment?.mode === 'dev' && !(environment instanceof DevEnvironment))
  )
}

/**
 * Component styles in a build outside Vite (plain Rolldown, tsdown): they are compiled by Vite as
 * in a build of Vite, which needs a config. The same goes for a build or server of another copy of
 * Vite, see {@link isOfOtherVite}: this one does not know its config.
 *
 * Vite starts the preprocessors for a config in the `buildStart` hook of its CSS plugin, and stops
 * them in `buildEnd`. A Sass compiler of `sass-embedded` is a process, which keeps Node.js running
 * until then. Without the first hook, nothing ever stops it.
 */
export class RolldownStyles {
  /** The config, once `load` is done. */
  config: ResolvedConfig | undefined

  #loading: Promise<void> | undefined
  #cssPlugin: Plugin | undefined
  #renewImports: (() => void) | undefined
  /** The builds that run: those of tsdown's formats share the plugin. */
  #builds = 0
  #compiling = 0
  #isStarted = false

  startBuild(): void {
    this.#builds++
    this.#renewImports?.()
  }

  endBuild(): Promise<void> {
    this.#builds = Math.max(this.#builds - 1, 0)
    return this.#stop()
  }

  /** Resolves the config for the project in `root`, once. */
  load(root: string): Promise<void> {
    this.#loading ??= this.#load(root)
    return this.#loading
  }

  /** Makes a config that is like `config`, which another copy of Vite made, once. */
  loadLike(config: ResolvedConfig): Promise<void> {
    this.#loading ??= this.#load(config.root).then(() => {
      // The hooks of the CSS plugin know the config by its identity.
      Object.assign(this.config!, config)
      this.#renewImports = undefined
    })
    return this.#loading
  }

  /** Runs `work`, which compiles a style with the config. */
  async compile<T>(work: () => Promise<T>): Promise<T> {
    this.#compiling++
    try {
      if (!this.#isStarted) {
        this.#isStarted = true
        await this.#callHook('buildStart')
      }
      return await work()
    } finally {
      this.#compiling--
      // A build that failed ends before the styles that it was compiling.
      await this.#stop()
    }
  }

  async #load(root: string): Promise<void> {
    const nodeEnv = process.env['NODE_ENV']
    this.config = await resolveConfig(
      {
        root,
        configFile: false,
        envDir: false,
        logLevel: 'warn',
        css: {
          lightningcss: lightningCssOptions(),
          // As in the hook `config` of the plugin.
          preprocessorOptions: { scss: { quietDeps: true }, sass: { quietDeps: true } },
        },
      },
      'build',
      'production',
      'production',
    )
    // Vite sets it for the process when it is not set.
    if (nodeEnv === undefined) delete process.env['NODE_ENV']
    this.#cssPlugin = this.config.plugins.find(({ name }) => name === 'vite:css')
    this.#renewImports = renewStyleImports(this.config)
  }

  async #stop(): Promise<void> {
    if (!this.#isStarted || this.#builds > 0 || this.#compiling > 0) return
    this.#isStarted = false
    await this.#callHook('buildEnd')
  }

  async #callHook(name: 'buildStart' | 'buildEnd'): Promise<void> {
    const hook = this.#cssPlugin?.[name]
    // Neither reads its context or its arguments.
    await ((typeof hook === 'function' ? hook : hook?.handler) as (() => unknown) | undefined)?.()
  }
}
