/**
 * Records what Angular's own `DomElementSchemaRegistry` and `SelectorMatcher` (the sources of the
 * submodule) answer, as the golden files of `tests/dom_element_schema.rs` and
 * `tests/directive_matching.rs`.
 *
 *     node crates/oxc_angular_binder/tools/golden.cjs [options]
 *
 *     --out <dir>       write to this directory and not to `tests/golden/upstream`. Set
 *                       `BINDER_GOLDEN=<dir>` to run the Rust tests on it
 *     --matchers <n>    how many matchers with random selectors to record; 24 by default
 *     --seed <n>        another set of random selectors
 *
 * The golden files of the binder come from `crates/oxc_angular_tcb/tools/oracle/main.cjs`. Needs
 * `pnpm install` and the submodule.
 */
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { parseArgs } = require('node:util')

const { loadUpstream } = require('../../oxc_angular_tcb/tools/oracle/upstream.cjs')

globalThis.ngDevMode = false
const load = loadUpstream({
  patch: (_, text) => text,
  cache: path.join(os.tmpdir(), 'oxc-angular-binder-golden'),
})

const { values: options } = parseArgs({
  options: {
    out: { type: 'string', default: path.join(__dirname, '../tests/golden/upstream') },
    matchers: { type: 'string', default: '24' },
    seed: { type: 'string', default: '1' },
  },
})

/** Every element, asked about every property, attribute and event that any element has. */
function recordSchema() {
  const { DomElementSchemaRegistry, _ATTR_TO_PROP } = load(
    'compiler/src/schema/dom_element_schema_registry.ts',
  )
  const registry = new DomElementSchemaRegistry()
  const elements = registry.allKnownElementNames()

  const names = new Set([
    '',
    'o',
    'on',
    'On',
    'ON',
    'onclick',
    'onClick',
    'ONFOO',
    'once',
    '\u014Dn',
  ])
  for (const name of ['nope', 'unknown', 'constructor', '__proto__', 'webkitAnimationEnd', 'ID']) {
    names.add(name)
  }
  for (const [attribute, property] of _ATTR_TO_PROP) names.add(attribute).add(property)
  for (const element of elements) {
    for (const name of registry.allKnownAttributesOfElement(element)) names.add(name)
    for (const name of registry.allKnownEventsOfElement(element)) {
      names.add(name).add(name.toUpperCase())
    }
  }
  const allNames = [...names]
  const indices = new Map(allNames.map((name, index) => [name, index]))

  // The lists as indices into `names`, once each.
  const lists = new Map()
  const listOf = (list) => {
    const key = JSON.stringify(list.map((name) => indices.get(name)))
    if (!lists.has(key)) lists.set(key, lists.size)
    return lists.get(key)
  }

  const schemas = [[], ['custom-elements'], ['no-errors-schema']]
  schemas.push([...schemas[1], ...schemas[2]])
  const tags = new Set(['', ':foo', 'abc', 'h7', 'my-cmp', ':svg:my-cmp', ':foo:my-cmp', 'MY-CMP'])
  for (const name of ['ng-container', 'ng-content', 'ng-template', 'constructor']) {
    for (const prefix of ['', ':svg:', ':math:', ':foo:']) tags.add(prefix + name)
    tags.add(name.toUpperCase())
  }
  for (const element of elements) {
    tags.add(element).add(element.toUpperCase())
    for (const prefix of [':svg:', ':SVG:', ':math:', ':xhtml:']) tags.add(prefix + element)
  }
  const answers = new Map()
  for (const tag of tags) {
    const metadata = schemas.map((names) => names.map((name) => ({ name })))
    const answer = {
      hasElement: metadata.map((schemas) => registry.hasElement(tag, schemas)),
      hasProperty: metadata.map((schemas) =>
        listOf(allNames.filter((name) => registry.hasProperty(tag, name, schemas))),
      ),
      attributes: listOf(registry.allKnownAttributesOfElement(tag)),
      events: listOf(registry.allKnownEventsOfElement(tag)),
    }
    const key = JSON.stringify(answer)
    if (!answers.has(key)) answers.set(key, { ...answer, tags: [] })
    answers.get(key).tags.push(tag)
  }

  const message = ({ error, msg }) => (error ? msg : null)
  return {
    elements,
    names: allNames.map((name) => {
      const mapped = registry.getMappedPropName(name)
      const property = message(registry.validateProperty(name))
      const attribute = message(registry.validateAttribute(name))
      return {
        name,
        ...(mapped !== name && { mapped }),
        ...(registry.isKnownEventOfAnyElement(name) && { isEvent: true }),
        ...(property !== null && { property }),
        ...(attribute !== null && { attribute }),
      }
    }),
    schemas,
    lists: [...lists.keys()].map((key) => JSON.parse(key)),
    answers: [...answers.values()],
  }
}

/** A generator of numbers below `n`: mulberry32. */
function random(seed) {
  let state = seed
  return (n) => {
    state = (state + 0x6d2b79f5) | 0
    let t = Math.imul(state ^ (state >>> 15), 1 | state)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return Math.floor((((t ^ (t >>> 14)) >>> 0) / 4294967296) * n)
  }
}

/** Random selectors, and the nodes of random templates that match them. */
function recordMatching(count, seed) {
  const { parseTemplate } = load('compiler/src/render3/view/template.ts')
  const { createCssSelectorFromNode } = load('compiler/src/render3/view/util.ts')
  const { CssSelector, SelectorMatcher } = load('compiler/src/directive_matching.ts')
  const { Element, Template } = load('compiler/src/render3/r3_ast.ts')

  const next = random(seed)
  const pick = (values) => values[next(values.length)]
  const times = (n, f) => Array.from({ length: n }, f)

  const elements = ['a', 'b', 'B', 'x-y', 'ng-template', 'svg']
  const classes = ['a', 'b', 'B', 'c-d', 'é', 'É']
  const attributes = ['a', 'b', 'B', 'x.y', 'c-d', 'x$', '0', '7', 'é', 'xlink:a']
  const contents = ['', '', 'a', 'A', 'a b', '*', 'é', 'É']

  /** An attribute's name as a selector has it: `$` is an operator unless it is escaped. */
  const attribute = () => pick(attributes).replaceAll('$', '\\$')
  const simple = () => {
    const parts = []
    if (next(3) === 0) parts.push(pick([...elements, '*', ':svg:a', 'ng-template']))
    parts.push(...times(next(3), () => `.${pick(classes)}`))
    parts.push(
      ...times(next(3), () =>
        pick([
          () => `[${attribute()}]`,
          () => `[${attribute()}=${pick(['a', 'A', '*', 'é'])}]`,
          () => `[${attribute()}="${pick(contents)}"]`,
        ])(),
      ),
    )
    return parts.join('') || '*'
  }
  const selector = () => {
    const nots = times(pick([0, 0, 0, 1, 1, 2]), () => `:not(${simple()})`).join('')
    return (nots !== '' && next(3) === 0 ? '' : simple()) + nots
  }

  const node = (depth) => {
    const tag = pick(elements)
    const parts = [tag]
    if (next(2) === 0) {
      const names = times(next(4), () => pick(classes))
      parts.push(
        `class="${pick(['', ' '])}${names.join(pick([' ', '  ', '\n']))}${pick(['', ' '])}"`,
      )
    }
    parts.push(
      ...times(next(4), () => {
        const name = pick(attributes)
        const value = `="${pick(contents).replace('*', 'a')}"`
        return pick([
          () => name,
          () => `${name}${value}`,
          () => `${name}="*"`,
          () => `[${name}]="v"`,
          () => `(${name})="v"`,
          () => `[(${name})]="v"`,
          () => `#${pick(['a', 'b'])}`,
          () => `i18n-${name}`,
          () => `[attr.${name}]="v"`,
          () => `[class.${name}]="v"`,
          () => `*a="let b of c"`,
          () => `*${pick(['a', 'b'])}="v"`,
          () => `[class]="v"`,
        ])()
      }),
    )
    const children = depth < 2 ? times(next(3), () => node(depth + 1)).join('') : ''
    return `<${parts.join(' ')}>${children}</${tag}>`
  }

  const matchers = times(count, () => {
    const selectors = times(12, () => times(pick([1, 1, 1, 2, 3]), selector).join(', '))
    const matcher = new SelectorMatcher()
    const names = new Map()
    selectors.forEach((text, index) => {
      const parsed = CssSelector.parse(text)
      parsed.forEach((selector, i) => names.set(selector, `${index}.${i}`))
      matcher.addSelectables(parsed, index)
    })
    const templates = times(12, () => {
      let text, nodes, errors
      do {
        text = node(0) + node(0)
        ;({ nodes, errors } = parseTemplate(text, 'a.html', {}))
        // What the parser returns after an error, such as for two `*` on an element, is not at stake.
      } while (errors !== null)
      const matches = []
      const visit = (node) => {
        if (node instanceof Element || node instanceof Template) {
          const matched = []
          const isMatch = matcher.match(createCssSelectorFromNode(node), (selector, index) => {
            if (names.get(selector).split('.')[0] !== String(index)) throw new Error('context')
            matched.push(names.get(selector))
          })
          matches.push(`${isMatch} ${matched.join(' ')}`.trim())
        }
        node.children?.forEach(visit)
      }
      nodes.forEach(visit)
      return { text, matches }
    })
    return { selectors, templates }
  })
  return { matchers }
}

fs.mkdirSync(options.out, { recursive: true })
const write = (name, data) => {
  const lines = Object.entries(data).map(([key, value]) => {
    const items = value.map((item) => JSON.stringify(item)).join(',\n')
    return `${JSON.stringify(key)}: [\n${items}\n]`
  })
  const file = path.join(options.out, `${name}.json`)
  fs.writeFileSync(file, `{\n${lines.join(',\n')}\n}\n`)
  console.log(file, fs.statSync(file).size)
}
write('dom_element_schema', recordSchema())
write('directive_matching', recordMatching(Number(options.matchers), Number(options.seed)))
