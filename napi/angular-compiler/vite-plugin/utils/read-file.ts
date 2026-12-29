import { readFile, stat } from 'node:fs/promises'

/**
 * How many files are read at once: Node.js does four things at the same time, and a process may only
 * be allowed to open 256 files (the default on macOS), which Vite needs, too.
 */
const MAX_OPEN_FILES = 10

let openFiles = 0
const waiting: (() => void)[] = []

/** The text of `file`, once others are read: a change of branch can edit thousands at once. */
async function readText(file: string): Promise<string> {
  if (openFiles < MAX_OPEN_FILES) openFiles++
  else await new Promise<void>((resolve) => waiting.push(resolve))
  try {
    return await readFile(file, 'utf-8')
  } finally {
    // The next one takes the place.
    const next = waiting.shift()
    if (next) next()
    else openFiles--
  }
}

/** How recently an empty file must have been written for its contents to be on their way. */
const RECENT_MS = 1000

/**
 * The text of `file`, which may be being saved: most editors, and `fs.writeFile`, empty a file
 * before they write it. Vite's watcher reports that, but drops an event in the 50 ms after it. So
 * an empty file is read again for up to 100 ms, like Vite reads one for its plugins, unless it has
 * been empty for longer: empty stylesheets are common.
 */
export async function readModifiedFile(file: string): Promise<string> {
  let content = await readText(file)
  if (content === '' && Date.now() - (await stat(file)).mtimeMs < RECENT_MS) {
    for (let n = 0; n < 10 && content === ''; n++) {
      await new Promise((resolve) => setTimeout(resolve, 10))
      content = await readText(file)
    }
  }
  return content
}
