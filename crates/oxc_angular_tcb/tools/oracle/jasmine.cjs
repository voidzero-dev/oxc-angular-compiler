/**
 * The part of Jasmine that the recorded specs use. The expectations are checked too: a spec that
 * fails here means that the oracle does not run upstream's code as its own tests do.
 */
const { isDeepStrictEqual } = require('node:util')

/** `runInEachFileSystem` declares every spec for four file systems; one is enough. */
const OTHER_FILE_SYSTEM = /^<<FileSystem: (?!Native>)/

const asymmetric = (matches) => ({ asymmetricMatch: matches })

function equals(actual, expected) {
  if (typeof expected?.asymmetricMatch === 'function') return expected.asymmetricMatch(actual)
  if (Array.isArray(expected)) {
    return (
      Array.isArray(actual) &&
      actual.length === expected.length &&
      expected.every((value, index) => equals(actual[index], value))
    )
  }
  if (
    Object.getPrototypeOf(Object(expected)) === Object.prototype &&
    expected !== null &&
    typeof actual === 'object' &&
    actual !== null
  ) {
    const keys = (value) => Object.keys(value).filter((key) => value[key] !== undefined)
    return (
      keys(actual).length === keys(expected).length &&
      keys(expected).every((key) => equals(actual[key], expected[key]))
    )
  }
  return isDeepStrictEqual(actual, expected)
}

const contains = (actual, expected) =>
  typeof actual === 'string'
    ? actual.includes(expected)
    : [...actual].some((value) => equals(value, expected))

const thrown = (run) => {
  try {
    run()
  } catch (error) {
    return error
  }
}

const matches = (message, expected) =>
  expected === undefined ||
  (expected instanceof RegExp ? expected.test(message) : message === expected)

const MATCHERS = {
  toBe: (actual, expected) => Object.is(actual, expected),
  toEqual: equals,
  toContain: contains,
  toMatch: (actual, expected) => new RegExp(expected).test(actual),
  toBeTrue: (actual) => actual === true,
  toBeFalse: (actual) => actual === false,
  toBeTruthy: (actual) => !!actual,
  toBeFalsy: (actual) => !actual,
  toBeNull: (actual) => actual === null,
  toBeDefined: (actual) => actual !== undefined,
  toBeUndefined: (actual) => actual === undefined,
  toBeGreaterThan: (actual, expected) => actual > expected,
  toBeInstanceOf: (actual, expected) => actual instanceof expected,
  toHaveSize: (actual, expected) => (actual.length ?? actual.size) === expected,
  toHaveBeenCalled: (spy) => spy.calls.length > 0,
  toHaveBeenCalledWith: (spy, ...expected) => contains(spy.calls, expected),
  toThrow: (run) => thrown(run) !== undefined,
  toThrowError: (run, ...expected) => {
    const error = thrown(run)
    return error !== undefined && matches(error.message, expected.at(-1))
  },
}

function expectation(actual, negated, context = '') {
  return new Proxy(
    {},
    {
      get(_, name) {
        if (name === 'not') return expectation(actual, !negated, context)
        if (name === 'withContext') return (text) => expectation(actual, negated, `${text}: `)
        const matcher = MATCHERS[name]
        if (matcher === undefined) throw new Error(`The matcher ${String(name)} is not supported`)
        return (...expected) => {
          if (matcher(actual, ...expected) === negated) {
            const [got, want] = [actual, expected[0]].map((v) => String(v).slice(0, 400))
            throw new Error(
              `${context}Expected ${got} ${negated ? 'not ' : ''}${String(name)} ${want}`,
            )
          }
        }
      },
    },
  )
}

/** Runs the specs that `declare` declares and calls `onSpec` with the name of each before it. */
async function runSpecs(declare, onSpec) {
  const root = { name: '', before: [], after: [], entries: [] }
  let suite = root
  const describe = (name, body) => {
    if (OTHER_FILE_SYSTEM.test(name)) return
    const parent = suite
    suite = { name, before: [], after: [], entries: [] }
    parent.entries.push(suite)
    body()
    suite = parent
  }
  const it = (name, body) => suite.entries.push({ name, body })
  Object.assign(globalThis, {
    describe,
    fdescribe: describe,
    xdescribe: () => {},
    it,
    fit: it,
    xit: () => {},
    beforeEach: (body) => suite.before.push(body),
    afterEach: (body) => suite.after.push(body),
    beforeAll: (body) => suite.entries.push({ body }),
    afterAll: (body) => suite.entries.push({ body }),
    expect: (actual) => expectation(actual, false),
    fail: (message) => {
      throw new Error(message)
    },
    jasmine: {
      objectContaining: (expected) =>
        asymmetric((actual) =>
          Object.keys(expected).every((key) => equals(actual?.[key], expected[key])),
        ),
      arrayContaining: (expected) =>
        asymmetric((actual) => expected.every((value) => contains(actual, value))),
      arrayWithExactContents: (expected) =>
        asymmetric(
          (actual) =>
            actual.length === expected.length && expected.every((value) => contains(actual, value)),
        ),
      stringMatching: (expected) => asymmetric((actual) => new RegExp(expected).test(actual)),
      stringContaining: (expected) => asymmetric((actual) => String(actual).includes(expected)),
      any: (type) => asymmetric((actual) => Object(actual) instanceof type),
      anything: () => asymmetric((actual) => actual != null),
      createSpy: () => {
        const spy = (...args) => {
          spy.calls.push(args)
          return spy.fake?.(...args)
        }
        spy.calls = Object.assign([], { count: () => spy.calls.length })
        spy.and = { callFake: (fake) => Object.assign(spy, { fake }) }
        return spy
      },
      addMatchers: () => {},
      DEFAULT_TIMEOUT_INTERVAL: 0,
    },
    spyOn: () => {
      throw new Error('spyOn is not supported')
    },
  })
  declare()

  const results = { passed: 0, failed: [] }
  const run = async (node, names, before, after) => {
    if (node.entries === undefined) {
      if (node.name === undefined) return node.body()
      const name = [...names, node.name]
        .filter((part) => part && !part.startsWith('<<FileSystem'))
        .join(' ')
      onSpec(name)
      try {
        for (const hook of before) await hook()
        await node.body()
        results.passed++
      } catch (error) {
        results.failed.push({ title: name, error })
      } finally {
        for (const hook of after) await hook()
      }
      return
    }
    for (const entry of node.entries) {
      await run(
        entry,
        [...names, node.name],
        [...before, ...node.before],
        [...node.after, ...after],
      )
    }
  }
  await run(root, [], [], [])
  return results
}

module.exports = { runSpecs }
