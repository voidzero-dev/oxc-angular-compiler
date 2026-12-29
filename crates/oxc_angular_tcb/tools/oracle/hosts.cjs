/**
 * Calls upstream's `createHostElement` for classes that no compilation gets there with: ngtsc
 * reports errors in host bindings, and an element without bindings is no element.
 */
const describe = require('./describe.cjs')
const { ts } = require('./upstream.cjs')

/** Each is the body of a class; a `host` property stands for that of the decorator. */
const CLASSES = [
  // The kinds of keys and values.
  `host = {}`,
  `host = {'[a]': 'b', '[attr.b]': 'b', '[class.c]': 'b', '[style.d.px]': 'b', '[@e]': 'b', '[animate.enter]': 'b'}`,
  `host = {'[a]': b, [c]: 'd', e: '[f]', 'g': 'h', ['[i]']: 'j', 1: '2'}`,
  `host = {'[a': 'b', 'a]': 'b', '(a': 'b', 'a)': 'b', '[]': 'b', '()': 'b', '[(a)]': 'b', '': 'b'}`,
  "host = {'[a]': `b`, '(a)': `b()`, '[b]': `b${c}`}",
  // Events.
  `host = {'(a)': 'b()', '(a:b)': 'b()', '( a : b )': 'b()', '(:a)': 'b()', '(a:)': 'b()', '(a:b:c)': 'b()'}`,
  `host = {'(@a)': 'b()', '(@a.DONE)': 'b()', '(@a . Start )': 'b()', '(@a.b.c)': 'b()', '(@)': 'b()', '(@.)': 'b()'}`,
  `host = {'(animate.enter)': 'b()', '(animate.a:b)': 'b()', '(a:animate.b)': 'b()', '(attr.a)': 'b()'}`,
  `host = {'(a)': '', '(b)': ' ', '(c)': '// d', '(d)': 'a; b = $event', '(e)': 'a =', '(f)': ';', '(g)': 'a?.b = 1', '(h)': 'é'}`,
  // Values that upstream leaves out.
  `host = {'[a]': 'b |'}`,
  `host = {'[a]': '', '[b]': 'b +', '[c]': 'b = 1', '[d]': 'b; c', '[e]': '{{ b }}', '[f]': 'b | c', '[g]': 'a // b'}`,
  `host = {'[a]': '-b | c', '[d]': 'f(b | c)', '[e]': '[b | c]', '[f]': 'x => b | c', '[g]': 'b?.[c | d]', '[h]': '{a: b | c}'}`,
  // Escape characters, which move spans.
  `host = {'[a]': 'b + \\'c\\' + d', '(a)': 'b(\\'c\\', d.e, [f], {g: h})', '[b]': '\\u0062 + c', '[c]': '\\x62'}`,
  `host = {'[a]': 'é + \\'ü\\' + 𝒳 + "𝒳" + b', '[b]': '"é" + b.c'}`,
  `host = {'[a]': 'b(\\'é\\', "ü") + c', '[b]': '\\u{1f600}é', '[c]': '"\\u{1f600}" + "é"', '(d)': 'é(\\'\\')', '(e)': "f('\\u00e9')"}`,
  "host = {'[a]': '`b\\\\n${c}d${e}` + f`g${h}`', '[b]': '\\n b \\n + c', '(c)': 'a = \\'\\'; b(!c, -d, e!, typeof f, void g, (h), /i/, ...j)'}",
  "host = {'[a]': '\\\\', '[b]': 'a ? \\'b\\' : c?.d?.[e]?.(f)', '(b)': 'a.b = \\'c\\'; a[b] = c; (x => x + a)(\\'b\\')'}",
  // Decorators.
  `@HostBinding() a = 1; @HostBinding('attr.b') b = 1; @HostBinding('') c = 1; @HostBinding(d) d = 1; @HostBinding('@e') 'e-e' = 1; @HostBinding('animate.x') f = 1`,
  `@HostBinding() 'class.a' = 1; @HostBinding() 'attr.' = 1; @HostBinding('class.b.c') é = 1; @HostBinding('style.a.b.%') g = 1`,
  `@HostBinding(\`a\`) a = 1; @HostBinding('\\u0062') b = 1; @HostBinding() '' = 1`,
  `@HostListener() a() {} @HostListener(b) b() {} @HostListener('') c() {} @HostListener('d') 'd-d'() {} @HostListener('window:e') e() {}`,
  `@HostListener('@a.done') a() {} @HostListener('@b') b() {} @HostListener('animate.leave') c() {} @HostListener(' a : b ') d() {}`,
  `@HostListener('a', ['$event', '$event.b + \\'c\\' + d', '', 'b |', 'b | c', e, 1, \`f\`, 'a = 1', '{{ g }}', 'é.a', '"𝒳".a +']) a() {}`,
]

const SELECTORS = [null, '', 'a', 'a, b[c]', '[a]', ':not(a)', 'a:not(b), .c', '*', 'svg:a']

/** The arguments of `createHostElement` for a class, made as ngtsc's `extractHostBindings` does. */
function argumentsOf(load, body, type, selector) {
  const { sourceNodeFromTs: node } = load(
    'compiler-cli/src/ngtsc/annotations/directive/src/shared.ts',
  )
  const { createSourceSpan: span } = load('compiler-cli/src/ngtsc/annotations/common/src/util.ts')
  const file = ts.createSourceFile('a.ts', `class A { ${body} }`, ts.ScriptTarget.Latest, true)
  const [literals, bindings, listeners] = [[], [], []]
  for (const member of file.statements[0].members) {
    if (member.initializer?.properties !== undefined && member.name.getText() === 'host') {
      for (const property of member.initializer.properties) {
        const { name, initializer } = property
        literals.push({ key: node(name), value: node(initializer), sourceSpan: span(property) })
      }
      continue
    }
    for (const decorator of ts.getDecorators(member) ?? []) {
      const [first, second] = decorator.expression.arguments
      const common = {
        memberName: node(member.name),
        memberSpan: span(member),
        decoratorSpan: span(decorator),
      }
      if (decorator.expression.expression.text === 'HostBinding') {
        bindings.push({ ...common, arguments: first === undefined ? [] : [node(first)] })
      } else {
        listeners.push({
          ...common,
          eventName: first === undefined ? null : node(first),
          arguments: second === undefined ? [] : second.elements.map(node),
        })
      }
    }
  }
  return [type, selector, span(file.statements[0].name), literals, bindings, listeners]
}

/** What `createHostElement` gets and makes for each class. */
function recordHosts(recorder, classes = CLASSES) {
  const { createHostElement } = recorder.load('compiler/src/typecheck/host_bindings.ts')
  return classes.map((body, index) => {
    const type = index % 2 === 0 ? 'directive' : 'component'
    const args = argumentsOf(recorder.load, body, type, SELECTORS[index % SELECTORS.length])
    const element = createHostElement(...args)
    return {
      name: body,
      host: recorder.hostArguments(args, element?.tagNames ?? []),
      hostTree: element === null ? [] : describe.tree(undefined, element),
    }
  })
}

module.exports = { recordHosts }
