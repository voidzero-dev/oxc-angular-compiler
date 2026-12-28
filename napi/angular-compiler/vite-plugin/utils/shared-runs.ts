/**
 * Runs something for a key, but not once for each of very many calls at about the same time: when
 * two runs go on, the calls after that share the next one, which begins when one of these ends. So
 * no call gets what was begun before it.
 */
export class SharedRuns<T> {
  readonly #running = new Map<string, Set<Promise<T>>>()
  readonly #next = new Map<string, Promise<T>>()

  run(key: string, run: () => Promise<T>): Promise<T> {
    const running = this.#running.get(key) ?? new Set()
    this.#running.set(key, running)
    const start = (): Promise<T> => {
      this.#next.delete(key)
      const promise = run().finally(() => running.delete(promise))
      running.add(promise)
      return promise
    }
    if (running.size < 2) return start()
    const next = this.#next.get(key) ?? Promise.race(running).then(start, start)
    this.#next.set(key, next)
    return next
  }
}
