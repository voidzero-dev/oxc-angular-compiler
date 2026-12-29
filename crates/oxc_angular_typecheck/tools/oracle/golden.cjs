/**
 * Writes recordings as golden files: JSON with a table entry or a case per line, so that a change
 * shows which cases it touches. A field that is null, false or empty is left out.
 */
const fs = require('node:fs')
const path = require('node:path')

/** Leaves out the fields that have their default value. */
function compact(value) {
  if (Array.isArray(value)) return value.map(compact)
  if (value === null || typeof value !== 'object') return value
  const result = {}
  for (const [key, field] of Object.entries(value)) {
    const short = compact(field)
    if (short === null || short === undefined || short === false) continue
    if (typeof short === 'object' && Object.keys(short).length === 0) continue
    result[key] = short
  }
  return result
}

/** A list without duplicates that cases refer to by index. */
class Table {
  lines = []
  indices = new Map()

  add(value) {
    const line = JSON.stringify(typeof value === 'string' ? value : compact(value))
    if (!this.indices.has(line)) this.indices.set(line, this.lines.push(line) - 1)
    return this.indices.get(line)
  }
}

/** What the binder gets: `Target` of `oxc_angular_binder`'s `tests/support/golden.rs`. */
function target(record, directives) {
  const { template, host, hostDirectives, matcher, foreign } = record
  return {
    template,
    host,
    hostDirectives,
    directives: record.directives.map((directive) => directives.add(directive)),
    matcher,
    foreign,
  }
}

/**
 * Writes cases. Texts are in a table, as many specs share their files. `typings` has the files of
 * packages, by name; only what differs from them is written.
 */
function writeCases(file, header, cases, typings) {
  const [directives, texts] = [new Table(), new Table()]
  const table = (files) =>
    files
      .filter(([name, text]) => typings.get(name) !== text)
      .map(([name, text]) => [name, texts.add(text)])
  const lines = cases.map((record) => {
    const { disk, files, shims, sources, ...rest } = record
    return JSON.stringify(
      compact({
        ...rest,
        files: table(files ?? Object.entries(disk)),
        shims: table(shims ?? []),
        sources: (sources ?? []).map(({ classes, ...source }) => ({
          ...source,
          classes: classes.map(({ binding, node: _node, ...described }) => ({
            ...described,
            target: binding && target(binding, directives),
          })),
        })),
      }),
    )
  })
  const list = (lines) => (lines.length === 0 ? '[]' : `[\n${lines.join(',\n')}\n]`)
  const parts = [
    ...Object.entries(header).map(([key, value]) => `"${key}": ${JSON.stringify(value)}`),
    `"count": ${lines.length}`,
    `"directives": ${list(directives.lines)}`,
    `"texts": ${list(texts.lines)}`,
    `"cases": ${list(lines)}`,
  ]
  const contents = `{\n${parts.join(',\n')}\n}\n`
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, contents)
  console.log(`${file}: ${lines.length} cases, ${(contents.length / 1024).toFixed(0)} KiB`)
}

/** Writes the typings that the cases read. */
function writeTypings(file, typings) {
  const lines = [...typings]
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map((entry) => JSON.stringify(entry))
  fs.writeFileSync(file, `[\n${lines.join(',\n')}\n]\n`)
  console.log(`${file}: ${typings.size} files`)
}

module.exports = { compact, writeCases, writeTypings }
