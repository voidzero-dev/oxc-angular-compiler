import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import type { TypeCheckChanges, TypeCheckOptions, TypeCheckOutput, TypeCheckResult } from '#binding'

import { stampOf, statsOf } from '../type-check/file-system.js'
import { pathKey } from './case-sensitive.js'
import { TypeCheckProcess } from './type-check-process.js'

/** The option `templateTransform` of the plugin. */
export type TemplateTransform = (content: string, filePath: string) => string

/** What a check reads besides templates. */
const NO_TEMPLATE = /\.(?:[cm]?[jt]sx?|json|css|s[ac]ss|less|styl(?:us)?|p(?:ost)?css|sss)$/i

/**
 * Type checks the templates as `templateTransform` returns them.
 *
 * Only a result tells which files are templates. So a second check follows the first one. It takes a
 * fifth of the time, as the type checker still has all that does not depend on them.
 */
export class TransformedTypeCheck extends TypeCheckProcess {
  readonly #transform: TemplateTransform
  /** The templates by {@link pathKey}, with what the file was like when it was read. */
  readonly #templates = new Map<string, { file: string; stamp?: string }>()

  constructor(options: TypeCheckOptions, output: TypeCheckOutput, transform: TemplateTransform) {
    super(options, output)
    this.#transform = transform
  }

  override update(changes: TypeCheckChanges): void {
    super.update(changes)
    // The type checker reads these files from now on.
    for (const path of changes.changed ?? []) delete this.#templates.get(pathKey(path))?.stamp
  }

  protected override onCheck(): void {
    const files = Array.from(this.#templates.values(), ({ file }) => file)
    // Not every change has a name, and one that is gone would go on with its text.
    const gone = files.filter((file) => this.textOf(file) !== undefined && !statsOf(file))
    this.#give(this.#read(files), gone)
  }

  protected override onResult({ files }: TypeCheckResult): void {
    this.#give(this.#read(files.filter((file) => !NO_TEMPLATE.test(file))))
  }

  #give(files: Record<string, string>, changed: string[] = []) {
    if (changed.length > 0 || Object.keys(files).length > 0) super.update({ changed, files })
  }

  /** The texts of those that have changed since they were read, if the file has another one. */
  #read(files: string[]): Record<string, string> {
    const texts: Record<string, string> = {}
    for (const file of files) {
      const stats = statsOf(file)
      if (!stats) continue
      const key = pathKey(file)
      const stamp = stampOf(stats)
      if (this.#templates.get(key)?.stamp === stamp) continue
      this.#templates.set(key, { file, stamp })
      const text = this.#textFor(file)
      if (text !== undefined) texts[file] = text
    }
    return texts
  }

  #textFor(file: string): string | undefined {
    try {
      const content = readFileSync(file, 'utf-8')
      let text = content
      try {
        // With the path that the plugin gives it.
        text = this.#transform(content, resolve(file))
      } catch {
        // The plugin reports it.
      }
      return text === content && this.textOf(file) === undefined ? undefined : text
    } catch {
      return undefined // It is gone, and there is an event for that.
    }
  }
}
