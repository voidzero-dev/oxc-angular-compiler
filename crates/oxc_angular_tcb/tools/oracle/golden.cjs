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

const json = (value) => JSON.stringify(compact(value))

/** A list without duplicates that cases refer to by index. */
class Table {
  lines = []
  indices = new Map()

  add(value) {
    const line = json(value)
    if (!this.indices.has(line)) this.indices.set(line, this.lines.push(line) - 1)
    return this.indices.get(line)
  }
}

/** The part of a case that both crates read: what the binder gets. */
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

/** The shapes of the statements of a block, to choose a varied sample. */
function shapes(text) {
  return new Set(
    text.split('\n').map((line) =>
      line
        .replaceAll(/"(?:[^"\\]|\\.)*"/g, 's')
        .replaceAll(/\/\*[^*]*\*\//g, '')
        .replaceAll(/[\w$ɵ]+/g, 'x')
        .replaceAll(/(x\.)+x/g, 'x')
        .replaceAll(/\s+/g, ' '),
    ),
  )
}

/**
 * Chooses cases of up to `limit` KiB: always the one that adds the most new shapes of lines for its
 * size. `linesOf` gives what a case adds to a golden file, some of which other cases share.
 */
function sampled(records, limit, textOf, linesOf) {
  const candidates = new Map(
    records.map((record) => [record, { shapes: shapes(textOf(record)), lines: linesOf(record) }]),
  )
  const [chosen, seen] = [new Set(), new Set()]
  const size = (lines) => lines.reduce((sum, line) => sum + (seen.has(line) ? 0 : line.length), 0)
  for (let left = limit * 1024; ;) {
    let best = null
    for (const [record, { shapes, lines }] of candidates) {
      const added = shapes.difference(seen).size
      const cost = size(lines)
      if (added === 0) candidates.delete(record)
      else if (cost <= left && added / cost > (best?.score ?? 0))
        best = { record, cost, score: added / cost }
    }
    if (best === null) return records.filter((record) => chosen.has(record))
    const { shapes, lines } = candidates.get(best.record)
    for (const item of [...shapes, ...lines]) seen.add(item)
    chosen.add(best.record)
    candidates.delete(best.record)
    left -= best.cost
  }
}

function write(file, header, tables, cases) {
  const list = (lines) => (lines.length === 0 ? '[]' : `[\n${lines.join(',\n')}\n]`)
  const parts = [
    ...Object.entries(header).map(([key, value]) => `"${key}": ${JSON.stringify(value)}`),
    `"count": ${cases.length}`,
    ...Object.entries(tables).map(([key, table]) => `"${key}": ${list(table.lines)}`),
    `"cases": ${list(cases)}`,
  ]
  const contents = `{\n${parts.join(',\n')}\n}\n`
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, contents)
  console.log(`${file}: ${cases.length} cases, ${(contents.length / 1024).toFixed(0)} KiB`)
}

/** The cases without those that only repeat another one under a new name. */
function distinct(cases) {
  const seen = new Set()
  return cases.filter((value) => {
    const key = JSON.stringify({ ...value, name: '' })
    return !seen.has(key) && seen.add(key)
  })
}

/** Writes the golden file of `oxc_angular_binder`. */
function writeBindings(file, header, records, { sample, tree }) {
  const directives = new Table()
  // ngtsc binds each template twice. The first time is for `@defer` only.
  const isBlockless = records.every((record) => !record.isTypeChecked)
  const used = records.filter(
    (record) =>
      isBlockless || record.isTypeChecked || record.expect.at(-1)?.startsWith('defer blocks'),
  )
  const text = ({ expect }) => expect.join('\n')
  const lines = (record) => [
    json([record.template, record.host, record.matcher, record.expect]),
    ...record.directives.map(json),
  ]
  const kept = sample ? sampled(used, sample, text, lines) : used
  const cases = distinct(
    kept.map((record) =>
      compact({
        name: record.name,
        ...target(record, directives),
        expect: record.expect,
        tree: tree ? record.tree : null,
      }),
    ),
  )
  write(
    file,
    header,
    { directives },
    cases.map((value) => JSON.stringify(value)),
  )
}

/** Writes the golden file of `oxc_angular_tcb`. */
function writeBlocks(file, header, records, { sample }) {
  const [configs, directives, tcbDirectives] = [new Table(), new Table(), new Table()]
  const lines = ({ binding, tcbDirectives, ...block }) => [
    json([binding.template, binding.host, binding.matcher, { ...block, config: null }]),
    ...binding.directives.map(json),
    ...tcbDirectives.map(([, directive]) => json(directive)),
  ]
  const kept = sample ? sampled(records, sample, ({ text }) => text, lines) : records
  const cases = distinct(
    kept.map(({ name, binding, config, tcbDirectives: used, ...block }) =>
      compact({
        name,
        ...target(binding, directives),
        hostTree: binding.hostTree,
        config: configs.add(config),
        tcbDirectives: used.map(([directive, value]) => [directive, tcbDirectives.add(value)]),
        ...block,
      }),
    ),
  )
  write(
    file,
    header,
    { configs, directives, tcbDirectives },
    cases.map((value) => JSON.stringify(value)),
  )
}

/** Writes the golden file of whole check files. */
function writeContexts(file, header, records, { sample }) {
  const text = ({ updates, genesis }) => {
    const messages = genesis.flatMap(([, found]) => found.map(({ message }) => message))
    return [...updates.map(([, updated]) => updated), ...messages].join('\n')
  }
  const size = records.reduce((sum, record) => sum + json(record).length, 0)
  const isSampled = sample > 0 && size > sample * 1024
  const kept = isSampled ? sampled(records, sample, text, (record) => [json(record)]) : records
  const cases = distinct(kept.map(compact))
  write(
    file,
    header,
    {},
    cases.map((value) => JSON.stringify(value)),
  )
}

/** Writes the golden file of `createHostElement`. */
function writeHosts(file, records) {
  write(
    file,
    {},
    {},
    records.map((record) => JSON.stringify(compact(record))),
  )
}

module.exports = { writeBindings, writeBlocks, writeContexts, writeHosts }
