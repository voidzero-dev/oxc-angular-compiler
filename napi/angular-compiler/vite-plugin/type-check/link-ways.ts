import { basename, dirname, isAbsolute, join, parse, relative, resolve, sep } from 'node:path'

import { isForbidden, isIn, lstatOf, statsOf, targetOf } from './file-system.ts'
import type { OnEvent, Watched, Watchers } from './watchers.ts'

/**
 * The paths where something else can be put so that a link leads to that, each in a directory that
 * is not itself behind a link. At the last one is what it leads to now, or nothing.
 */
export type Way = readonly string[]

/** A directory that has something in it that links lead to. */
interface Place {
  watched: Watched | undefined
  /** By name, the links that lead there, and whether that is the end of their way. */
  links: Map<string, Map<string, boolean>>
}

/** How many links the system follows at most, as on Linux. */
const MOST_LINKS = 40

const SEPARATOR = sep === '/' ? '/' : /[\\/]/

/**
 * Watches what links lead to, and everything on the way there. The root counts as a link, as it can
 * be replaced too.
 *
 * @param onChange is called with a link if something has changed on its way. `isEnd` says whether
 *   that is what it leads to.
 */
export function createLinkWays(
  root: string,
  watchers: Watchers,
  onChange: (link: string, isEnd: boolean, event: string) => void,
) {
  const places = new Map<string, Place>()
  /** The root without links. */
  let realRoot = root

  const wayOf = (link: string, directory: string): Way => {
    const { root: top } = parse(link)
    const steps =
      link === root
        ? stepsOf(top, relative(top, link))
        : // The link itself is told by its directory.
          stepsOf(directory, basename(link)).slice(1)
    const end = steps.at(-1)
    if (link === root) realRoot = end ?? root
    // What the root is in is not replaced without it. And to watch the root of the file system is
    // to be told of everything on macOS.
    const isFixed = (step: string) => isIn(realRoot, step) || dirname(step) === parse(step).root
    return steps.filter((step) => step === end || !isFixed(step))
  }

  const enter = (step: string, link: string, isEnd: boolean) => {
    const directory = dirname(step)
    const place = places.get(directory) ?? { watched: undefined, links: new Map() }
    places.set(directory, place)
    const { links } = place
    const name = foldCase(basename(step))
    links.set(name, (links.get(name) ?? new Map()).set(link, isEnd))
    const onEvent: OnEvent = (event, name) => {
      // The directory itself is named like something in it.
      const isAll = name === null || name === basename(directory)
      const found = isAll ? [...links.values()] : [links.get(foldCase(name)) ?? []]
      for (const [link, isEnd] of found.flatMap((links) => [...links])) onChange(link, isEnd, event)
    }
    const stats = statsOf(directory)
    if (stats) place.watched = watchers.start(directory, stats, false, onEvent, place.watched)
  }

  const leave = (step: string, link: string) => {
    const place = places.get(dirname(step))
    const name = foldCase(basename(step))
    const links = place?.links.get(name)
    links?.delete(link)
    if (links?.size === 0) place!.links.delete(name)
    if (place?.links.size !== 0) return
    places.delete(dirname(step))
    watchers.stop(place.watched)
  }

  return {
    /** Watches the way of a link in a directory, and no longer what was on it before. */
    follow(link: string, directory: string, previous: Way): Way {
      let way = wayOf(link, directory)
      let current: Way
      do {
        for (const step of previous) if (!way.includes(step)) leave(step, link)
        for (const step of way) enter(step, link, step === way.at(-1))
        // It can have changed before it was watched.
        current = wayOf(link, directory)
        previous = way
        way = current
      } while (current.join(sep) !== previous.join(sep))
      return way
    },
    leave(link: string, way: Way): Way {
      for (const step of way) leave(step, link)
      return []
    },
    /**
     * Why something on a way is not watched, if that matters. A directory at its end is watched
     * itself, and it's rare that something is replaced that is in one that may not be read.
     */
    errorOf(way: Way, isDirectory: boolean): Error | undefined {
      const isEnough = (step: string) => isDirectory || step !== way.at(-1)
      const errors = way.map((step) => {
        const error = places.get(dirname(step))?.watched?.error
        return error && isForbidden(error) && isEnough(step) ? undefined : error
      })
      return errors.find((error) => error !== undefined)
    },
  }
}

/**
 * The paths that the system goes through to find what is at a path in a directory: each link, what
 * it leads to, and the directories of that. Ends with the first one that is missing.
 */
function stepsOf(directory: string, path: string): string[] {
  const steps = new Set<string>()
  const names = path.split(SEPARATOR)
  let current = directory
  let links = 0
  // A link can lead to itself.
  while (names.length > 0 && links < MOST_LINKS) {
    const name = names.shift()!
    if (name === '..') current = dirname(current)
    if (name === '..' || name === '.' || name === '') continue
    const step = join(current, name)
    steps.add(step)
    const stats = lstatOf(step)
    if (stats === undefined) break
    const target = stats.isSymbolicLink() ? targetOf(step) : undefined
    if (target === undefined) {
      current = step
      continue
    }
    links++
    if (isAbsolute(target)) current = parse(resolve(current, target)).root
    names.unshift(...target.slice(parse(target).root.length).split(SEPARATOR))
  }
  return [...steps]
}

/** A link can be written in another case than what it leads to, if the system does not care. */
function foldCase(name: string): string {
  return name.normalize().toLowerCase()
}
