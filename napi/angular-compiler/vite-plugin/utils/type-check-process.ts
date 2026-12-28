import { fork, type ChildProcess } from 'node:child_process'
import { existsSync } from 'node:fs'
import { posix, win32 } from 'node:path'

import type { TypeCheckChanges, TypeCheckOptions, TypeCheckOutput, TypeCheckResult } from '#binding'

import type { TypeCheckRequest, TypeCheckResponse } from '../type-check/protocol.js'
import { swapCase } from './case-sensitive.ts'

/** The type checker ended its process, or something else did. */
export class TypeCheckCrash extends Error {
  override name = 'TypeCheckCrash'
  /** The exit code of the process, if it was not ended by a signal. */
  readonly exitCode: number | null
  readonly signal: NodeJS.Signals | null

  constructor(message: string, exitCode: number | null, signal: NodeJS.Signals | null) {
    super(message)
    this.exitCode = exitCode
    this.signal = signal
  }
}

/** A process that runs `../type-check/worker.ts`. */
interface Worker {
  process: ChildProcess
  /** The answer to the first request, which says what to check. */
  opened: Promise<unknown>
  /** The ends of the requests that were not answered yet. */
  requests: Map<number, { resolve(result?: TypeCheckResult): void; reject(error: Error): void }>
  /** The end of what it wrote to stderr. */
  stderr: string
  /** How many bytes it used after the first check that it has finished, and after the last one. */
  memory: { first: number; last: number } | undefined
}

/** How much of what a crashed process wrote ends up in the error. */
const MAX_STDERR = 4096

/**
 * By how many bytes a process may grow before the next check gets a new one. The type checker frees
 * what a change replaces, but for about a megabyte with each change of the imports in a project
 * that has files outside of its `rootDir`.
 */
const MAX_GROWTH = 1.5 * 2 ** 30

/**
 * Type checks a project in a process of its own, and again after changes.
 *
 * The type checker is native code that ends its process if something goes wrong in it, or if it
 * runs out of memory. Here this is a {@link TypeCheckCrash}, and the next check runs in a new
 * process.
 *
 * The process starts with the first check. It ends with this one, however this one ends, and does
 * not keep this one from ending while no check runs.
 */
export class TypeCheckProcess {
  readonly #options: TypeCheckOptions
  readonly #output: TypeCheckOutput | undefined
  readonly #script: URL
  /** The texts that are used instead of those on the disk, for a new process, by {@link keyOf}. */
  readonly #files = new Map<string, { path: string; text: string }>()
  #worker: Worker | undefined
  /** What the process was not told yet. */
  #changes: TypeCheckChanges[] = []
  /** Counts the changes. */
  #revision = 0
  /** The check that is running or was the last one, for the files as they are now. */
  #check: Promise<TypeCheckResult> | undefined
  #isRunning = false
  #isClosed = false
  #nextId = 0

  /**
   * Throws if a path of `files` or `fileReplacements` is not absolute.
   *
   * @param options what to check
   * @param output what the results have in them
   * @param script another script than that of this package, for tests
   */
  constructor(options: TypeCheckOptions = {}, output?: TypeCheckOutput, script?: URL) {
    checkPaths(Object.keys(options.files ?? {}))
    checkPaths(Object.entries(options.fileReplacements ?? {}).flat())
    this.#options = options
    this.#output = output
    this.#setFiles(options.files)
    // The sources of this package run in Node as they are.
    const extension = import.meta.url.endsWith('.ts') ? 'ts' : 'js'
    this.#script = script ?? new URL(`../type-check/worker.${extension}`, import.meta.url)
  }

  /** The id of the process, if there is one now. */
  get pid(): number | undefined {
    return this.#worker?.process.pid
  }

  /**
   * Says what changed. A check that runs begins again when it is done, so that it never returns
   * the result for the files before the change. Throws if a path is not absolute, and then none of
   * the changes counts.
   */
  update(changes: TypeCheckChanges): void {
    checkPaths([...(changes.changed ?? []), ...Object.keys(changes.files ?? {})])
    for (const path of changes.changed ?? []) this.#files.delete(keyOf(path))
    this.#setFiles(changes.files)
    // A process that is not there yet finds everything as it is then.
    if (this.#worker) this.#changes.push(changes)
    this.#revision++
    if (!this.#isRunning) this.#check = undefined
  }

  /**
   * The result for the files as they are when it is there: a change during the check counts. All
   * that wait at the same time get the same result, and if nothing changed since the last check,
   * so does everybody else.
   *
   * After a {@link TypeCheckCrash} the error stays the result until there is a change, as another
   * process would end in the same way.
   */
  check(): Promise<TypeCheckResult> {
    if (this.#isClosed) return Promise.reject(new Error('The type checker was closed.'))
    this.#check ??= this.#run()
    return this.#check
  }

  /** Ends the process. A check that runs is rejected. */
  close(): void {
    this.#isClosed = true
    if (this.#worker) this.#stop(this.#worker)
  }

  #setFiles(files: Record<string, string> | undefined) {
    for (const [path, text] of Object.entries(files ?? {})) {
      const key = keyOf(path)
      // A process goes on to call a file as it did when its text came.
      this.#files.set(key, { path: this.#files.get(key)?.path ?? path, text })
    }
  }

  /** Ends a process at once, also during a check. */
  #stop(worker: Worker) {
    this.#end(worker, new Error('The type checker was closed.'))
    if (worker.process.connected)
      worker.process.send({ id: -1, type: 'close' } satisfies TypeCheckRequest)
    else worker.process.kill('SIGKILL')
  }

  async #run(): Promise<TypeCheckResult> {
    this.#isRunning = true
    try {
      for (;;) {
        const revision = this.#revision
        const worker = (this.#worker ??= this.#start())
        const hasChecked = worker.memory !== undefined
        try {
          const result = await this.#request(worker)
          const { first, last } = worker.memory!
          if (last - first > MAX_GROWTH) this.#stop(worker)
          if (revision === this.#revision) return result
        } catch (error) {
          // What led to the crash may be gone with the process, if it was not its first check.
          const isOther = hasChecked || revision !== this.#revision
          if (!(error instanceof TypeCheckCrash && isOther)) throw error
        }
      }
    } finally {
      this.#isRunning = false
    }
  }

  /** Tells the process what changed and lets it check once. */
  async #request(worker: Worker): Promise<TypeCheckResult> {
    const changes = this.#changes
    this.#changes = []
    const told = changes.map((changes) => this.#send(worker, { type: 'update', changes }))
    const result = this.#send(worker, { type: 'check', output: this.#output })
    await Promise.all([worker.opened, ...told, result])
    return (await result)!
  }

  #start(): Worker {
    const child = fork(this.#script, {
      // Not those of this process: a loader costs time and an inspector has its port already.
      execArgv: [],
      env: { ...process.env, NODE_OPTIONS: withoutInspector(process.env['NODE_OPTIONS']) },
      stdio: ['ignore', 'ignore', 'pipe', 'ipc'],
    })
    const worker: Worker = {
      process: child,
      opened: Promise.resolve(),
      requests: new Map(),
      stderr: '',
      memory: undefined,
    }
    child.stderr!.setEncoding('utf8').on('data', (text: string) => {
      worker.stderr = (worker.stderr + text).slice(-MAX_STDERR)
    })
    child.on('message', (response: TypeCheckResponse) => {
      if ('memory' in response && response.memory !== undefined) {
        const { memory } = response
        worker.memory = { first: worker.memory?.first ?? memory, last: memory }
      }
      const request = worker.requests.get(response.id)
      worker.requests.delete(response.id)
      if (worker.requests.size === 0) setReferenced(child, false)
      if ('error' in response) request?.reject(new Error(response.error))
      else request?.resolve(response.result)
    })
    // `close` rather than `exit`: only then stderr is complete.
    child.on('close', (exitCode, signal) => this.#end(worker, crash(worker, exitCode, signal)))
    child.on('error', (error) => this.#end(worker, error))
    const files = Object.fromEntries(
      Array.from(this.#files.values(), ({ path, text }) => [path, text]),
    )
    worker.opened = this.#send(worker, { type: 'open', options: { ...this.#options, files } })
    return worker
  }

  /** Forgets a process and rejects what it did not answer. */
  #end(worker: Worker, error: Error) {
    if (this.#worker === worker) {
      this.#worker = undefined
      this.#changes = []
    }
    setReferenced(worker.process, false)
    for (const request of worker.requests.values()) request.reject(error)
    worker.requests.clear()
  }

  #send(worker: Worker, request: DistributiveOmit<TypeCheckRequest, 'id'>) {
    const id = this.#nextId++
    return new Promise<TypeCheckResult | undefined>((resolve, reject) => {
      worker.requests.set(id, { resolve, reject })
      setReferenced(worker.process, true)
      // If it cannot be sent, the process has ended, and `close` says how.
      worker.process.send({ ...request, id } as TypeCheckRequest, () => {})
    })
  }
}

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never

/**
 * Throws what the type checker would. If it did, each process would do that at its start, as it gets
 * all texts then.
 */
function checkPaths(paths: string[]) {
  const system = process.platform === 'win32' ? win32 : posix
  const wrong = paths.find((path) => !system.isAbsolute(path))
  if (wrong !== undefined) throw new Error(`The path ${JSON.stringify(wrong)} is not absolute.`)
}

let isCaseSensitive: boolean | undefined

/**
 * The same for each way to write the path of a file, as the type checker compares paths: Windows
 * has two separators, and there and mostly on macOS the case does not count.
 */
function keyOf(path: string): string {
  const isWindows = process.platform === 'win32'
  // The type checker looks for its executable too.
  isCaseSensitive ??= !existsSync(swapCase(process.execPath))
  if (isCaseSensitive && !isWindows) return path
  // Each character for itself, or the last `Σ` of a word becomes another letter than the others.
  const key = path.replace(/[A-Z]|[^\0-\x7f\u0130]/gu, (character) => character.toLowerCase())
  return isWindows ? key.replaceAll('\\', '/') : key
}

/** Whether this process waits for the other one before it ends. */
function setReferenced(child: ChildProcess, isReferenced: boolean) {
  const method = isReferenced ? 'ref' : 'unref'
  child[method]()
  child.channel?.[method]()
  // A socket, though its type does not say so.
  ;(child.stderr as unknown as NodeJS.WriteStream | null)?.[method]?.()
}

/** `NODE_OPTIONS` without `--inspect` and the like: another process has the port already. */
function withoutInspector(options = ''): string {
  return options.replace(/(?<=^|\s)--inspect(-\S*)?(=\S*)?(?=\s|$)/g, '')
}

function crash(worker: Worker, exitCode: number | null, signal: NodeJS.Signals | null) {
  const stderr = worker.stderr.trim()
  let reason = 'ended unexpectedly'
  if (/out of memory|memory allocation of|address range is exhausted/i.test(stderr)) {
    reason = 'ran out of memory'
  } else if (signal === 'SIGKILL') {
    reason = 'was killed, maybe because the system ran out of memory'
  } else if (signal === 'SIGABRT' || exitCode === 134 || exitCode === ABORTED_ON_WINDOWS) {
    reason = 'crashed'
  }
  const code = signal ? `signal ${signal}` : `exit code ${exitCode}`
  const message = `The type checker ${reason} (${code}).${stderr && `\n${stderr}`}`
  return new TypeCheckCrash(message, exitCode, signal)
}

/** `STATUS_STACK_BUFFER_OVERRUN`, which is what `abort` of Rust is there. */
const ABORTED_ON_WINDOWS = 0xc0000409
