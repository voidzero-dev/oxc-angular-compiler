import { readFile, stat } from 'node:fs/promises'

/** How recently an empty file must have been written for its contents to be on their way. */
const RECENT_MS = 1000

/**
 * The text of `file`, which may be being saved: most editors, and `fs.writeFile`, empty a file
 * before they write it. Vite's watcher reports that, but drops an event in the 50 ms after it. So
 * an empty file is read again for up to 100 ms, like Vite reads one for its plugins, unless it has
 * been empty for longer: empty stylesheets are common.
 */
export async function readModifiedFile(file: string): Promise<string> {
  let content = await readFile(file, 'utf-8')
  if (content === '' && Date.now() - (await stat(file)).mtimeMs < RECENT_MS) {
    for (let n = 0; n < 10 && content === ''; n++) {
      await new Promise((resolve) => setTimeout(resolve, 10))
      content = await readFile(file, 'utf-8')
    }
  }
  return content
}
