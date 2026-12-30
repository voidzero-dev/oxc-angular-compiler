/**
 * Finds the start tags of an HTML page as parse5 finds them, such as the first
 * `<body>` start tag.
 *
 * The Angular CLI adds `ngcm` to the body with parse5-html-rewriting-stream, and
 * finds the `ngCspNonce` attribute with it, so this ports the parts of parse5 8
 * that decide where a tag is:
 *
 * - the tokenizer states (parse5 src/tokenizer/index.ts), with their names,
 * - the parser feedback that puts the tokenizer in a text state after
 *   `<script>`, `<style>`, `<title>`... outside SVG and MathML, and tracks those
 *   namespaces (parse5-sax-parser src/parser-feedback-simulator.ts).
 *
 * It builds no tokens: only tag names, attributes and offsets. Character
 * references never start or end a tag, so attribute values are as written,
 * except in the one value the feedback compares (see `isIntegrationPoint`).
 * A tag ends only at a `>`, so the end of the page ends the search in any state.
 */

export interface BodyStartTag {
  /**
   * Where an attribute added to the tag goes: after its last attribute, or
   * after its name when that attribute has `=` but no value (`<body a=>`),
   * since an attribute there would become that value.
   */
  attrsEnd: number
  /** Where the content of the element starts: after the `>` of the tag. */
  end: number
  /** Whether the tag has an `ngcm` attribute. */
  hasNgcm: boolean
}

/** A start tag, as parse5 emits it. */
export interface StartTag {
  /** The lowercase tag name. */
  name: string
  /**
   * The attributes by lowercase name, in the order of the tag, with values as
   * written (character references not decoded). A duplicate is dropped, as
   * parse5 drops it.
   */
  attrs: ReadonlyMap<string, string>
  /** The `<` of the tag. */
  start: number
  /** Where an attribute added to the tag goes (see BodyStartTag). */
  attrsEnd: number
  /** After the `>` of the tag. */
  end: number
}

/**
 * The first `<body>` start tag of `html`, or undefined when there is none or it
 * is cut off at the end. `html` has CR and CRLF read as LF, as the parse5
 * preprocessor reads them.
 */
export function bodyStartTag(html: string): BodyStartTag | undefined {
  let body: BodyStartTag | undefined
  forEachStartTag(html, (tag) => {
    if (tag.name !== 'body') return false
    body = { attrsEnd: tag.attrsEnd, end: tag.end, hasNgcm: tag.attrs.has('ngcm') }
    return true
  })
  return body
}

/**
 * Calls `visit` with each start tag of `html` in order, until it returns true.
 * A tag cut off at the end is not visited. `html` has CR and CRLF read as LF.
 */
export function forEachStartTag(html: string, visit: (tag: StartTag) => boolean | void): void {
  const feedback = new ParserFeedback()
  let state: State = 'DATA'
  let lastStartTagName = ''

  // The tag being read.
  let isStartTag = false
  let tagName = ''
  let attrs = new Map<string, string>()
  let selfClosing = false
  let tagStart = 0
  let nameEnd = 0
  let attrsEnd = 0
  let missingValue = false
  // Whether the step ends the tag.
  let emit = false
  // The attribute being read; a duplicate is dropped, as parse5 drops it.
  let attrName = ''
  let attrKept = false
  let valueStart = 0

  const createTag = (start: boolean) => {
    isStartTag = start
    tagName = ''
    attrs = new Map()
    selfClosing = false
    missingValue = false
  }
  const leaveAttrName = (end: number) => {
    attrKept = !attrs.has(attrName)
    if (attrKept) attrs.set(attrName, '')
    attrsEnd = end
  }
  const leaveAttrValue = (end: number) => {
    if (attrKept) attrs.set(attrName, html.slice(valueStart, end))
  }
  // Tokenizer.handleSpecialEndTag: `</` and the last start tag name end an
  // RCDATA, RAWTEXT or script data element when a space, `/` or `>` follows.
  // Returns the index after what it reads; else the `</` is text of `text`.
  const endTagOrText = (i: number, text: State): number => {
    const end = i + lastStartTagName.length
    const next = html.charCodeAt(end)
    const isEndTag =
      startsWithAsciiCaseInsensitive(html, i, lastStartTagName) &&
      (isTagWhitespace(next) || next === SOLIDUS || next === GREATER_THAN)
    if (!isEndTag) {
      state = text
      return i
    }
    createTag(false)
    tagName = lastStartTagName
    if (next === GREATER_THAN) emit = true
    else state = next === SOLIDUS ? 'SELF_CLOSING_START_TAG' : 'BEFORE_ATTRIBUTE_NAME'
    return end + 1
  }

  // A step that reads `c` moves past it (`i++`); one that only switches state
  // has the next state read it again, as parse5 reconsumes it.
  for (let i = 0; i < html.length;) {
    const c = html.charCodeAt(i)
    emit = false
    switch (state) {
      case 'DATA':
        if (c === LESS_THAN) state = 'TAG_OPEN'
        i++
        break
      case 'RCDATA':
        if (c === LESS_THAN) state = 'RCDATA_LESS_THAN_SIGN'
        i++
        break
      case 'RAWTEXT':
        if (c === LESS_THAN) state = 'RAWTEXT_LESS_THAN_SIGN'
        i++
        break
      case 'SCRIPT_DATA':
        if (c === LESS_THAN) state = 'SCRIPT_DATA_LESS_THAN_SIGN'
        i++
        break
      case 'PLAINTEXT':
        // Text to the end of the page.
        return

      case 'TAG_OPEN':
        if (isAsciiLetter(c)) {
          createTag(true)
          tagStart = i - 1
          state = 'TAG_NAME'
        } else if (c === EXCLAMATION) {
          state = 'MARKUP_DECLARATION_OPEN'
          i++
        } else if (c === SOLIDUS) {
          state = 'END_TAG_OPEN'
          i++
        } else if (c === QUESTION) {
          state = 'BOGUS_COMMENT'
        } else {
          state = 'DATA'
        }
        break
      case 'END_TAG_OPEN':
        if (isAsciiLetter(c)) {
          createTag(false)
          state = 'TAG_NAME'
        } else if (c === GREATER_THAN) {
          state = 'DATA'
          i++
        } else {
          state = 'BOGUS_COMMENT'
        }
        break
      case 'TAG_NAME':
        if (isTagWhitespace(c) || c === SOLIDUS || c === GREATER_THAN) {
          nameEnd = attrsEnd = i
          if (c === GREATER_THAN) emit = true
          else state = c === SOLIDUS ? 'SELF_CLOSING_START_TAG' : 'BEFORE_ATTRIBUTE_NAME'
        } else {
          tagName += nameChar(c)
        }
        i++
        break

      // RCDATA, RAWTEXT and script data end at the end tag of the element.
      case 'RCDATA_LESS_THAN_SIGN':
        if (c === SOLIDUS) {
          state = 'RCDATA_END_TAG_OPEN'
          i++
        } else {
          state = 'RCDATA'
        }
        break
      case 'RCDATA_END_TAG_OPEN':
        state = isAsciiLetter(c) ? 'RCDATA_END_TAG_NAME' : 'RCDATA'
        break
      case 'RCDATA_END_TAG_NAME':
        i = endTagOrText(i, 'RCDATA')
        break
      case 'RAWTEXT_LESS_THAN_SIGN':
        if (c === SOLIDUS) {
          state = 'RAWTEXT_END_TAG_OPEN'
          i++
        } else {
          state = 'RAWTEXT'
        }
        break
      case 'RAWTEXT_END_TAG_OPEN':
        state = isAsciiLetter(c) ? 'RAWTEXT_END_TAG_NAME' : 'RAWTEXT'
        break
      case 'RAWTEXT_END_TAG_NAME':
        i = endTagOrText(i, 'RAWTEXT')
        break
      case 'SCRIPT_DATA_LESS_THAN_SIGN':
        if (c === SOLIDUS) {
          state = 'SCRIPT_DATA_END_TAG_OPEN'
          i++
        } else if (c === EXCLAMATION) {
          state = 'SCRIPT_DATA_ESCAPE_START'
          i++
        } else {
          state = 'SCRIPT_DATA'
        }
        break
      case 'SCRIPT_DATA_END_TAG_OPEN':
        state = isAsciiLetter(c) ? 'SCRIPT_DATA_END_TAG_NAME' : 'SCRIPT_DATA'
        break
      case 'SCRIPT_DATA_END_TAG_NAME':
        i = endTagOrText(i, 'SCRIPT_DATA')
        break

      // `<!--` in a script escapes it: there `<script` double escapes it, and
      // a `</script>` then only ends the double escape.
      case 'SCRIPT_DATA_ESCAPE_START':
        if (c === HYPHEN) {
          state = 'SCRIPT_DATA_ESCAPE_START_DASH'
          i++
        } else {
          state = 'SCRIPT_DATA'
        }
        break
      case 'SCRIPT_DATA_ESCAPE_START_DASH':
        if (c === HYPHEN) {
          state = 'SCRIPT_DATA_ESCAPED_DASH_DASH'
          i++
        } else {
          state = 'SCRIPT_DATA'
        }
        break
      case 'SCRIPT_DATA_ESCAPED':
        if (c === HYPHEN) state = 'SCRIPT_DATA_ESCAPED_DASH'
        else if (c === LESS_THAN) state = 'SCRIPT_DATA_ESCAPED_LESS_THAN_SIGN'
        i++
        break
      case 'SCRIPT_DATA_ESCAPED_DASH':
        if (c === HYPHEN) state = 'SCRIPT_DATA_ESCAPED_DASH_DASH'
        else if (c === LESS_THAN) state = 'SCRIPT_DATA_ESCAPED_LESS_THAN_SIGN'
        else state = 'SCRIPT_DATA_ESCAPED'
        i++
        break
      case 'SCRIPT_DATA_ESCAPED_DASH_DASH':
        if (c === LESS_THAN) state = 'SCRIPT_DATA_ESCAPED_LESS_THAN_SIGN'
        else if (c === GREATER_THAN) state = 'SCRIPT_DATA'
        else if (c !== HYPHEN) state = 'SCRIPT_DATA_ESCAPED'
        i++
        break
      case 'SCRIPT_DATA_ESCAPED_LESS_THAN_SIGN':
        if (c === SOLIDUS) {
          state = 'SCRIPT_DATA_ESCAPED_END_TAG_OPEN'
          i++
        } else {
          state = isAsciiLetter(c) ? 'SCRIPT_DATA_DOUBLE_ESCAPE_START' : 'SCRIPT_DATA_ESCAPED'
        }
        break
      case 'SCRIPT_DATA_ESCAPED_END_TAG_OPEN':
        state = isAsciiLetter(c) ? 'SCRIPT_DATA_ESCAPED_END_TAG_NAME' : 'SCRIPT_DATA_ESCAPED'
        break
      case 'SCRIPT_DATA_ESCAPED_END_TAG_NAME':
        i = endTagOrText(i, 'SCRIPT_DATA_ESCAPED')
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPE_START':
        // `script` and the character after it, which is read as text.
        if (isScriptAt(html, i)) {
          state = 'SCRIPT_DATA_DOUBLE_ESCAPED'
          i += 7
        } else {
          state = 'SCRIPT_DATA_ESCAPED'
        }
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPED':
        if (c === HYPHEN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH'
        else if (c === LESS_THAN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED_LESS_THAN_SIGN'
        i++
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH':
        if (c === HYPHEN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH_DASH'
        else if (c === LESS_THAN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED_LESS_THAN_SIGN'
        else state = 'SCRIPT_DATA_DOUBLE_ESCAPED'
        i++
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH_DASH':
        if (c === LESS_THAN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED_LESS_THAN_SIGN'
        else if (c === GREATER_THAN) state = 'SCRIPT_DATA'
        else if (c !== HYPHEN) state = 'SCRIPT_DATA_DOUBLE_ESCAPED'
        i++
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPED_LESS_THAN_SIGN':
        if (c === SOLIDUS) {
          state = 'SCRIPT_DATA_DOUBLE_ESCAPE_END'
          i++
        } else {
          state = 'SCRIPT_DATA_DOUBLE_ESCAPED'
        }
        break
      case 'SCRIPT_DATA_DOUBLE_ESCAPE_END':
        if (isScriptAt(html, i)) {
          state = 'SCRIPT_DATA_ESCAPED'
          i += 7
        } else {
          state = 'SCRIPT_DATA_DOUBLE_ESCAPED'
        }
        break

      case 'BEFORE_ATTRIBUTE_NAME':
        if (isTagWhitespace(c)) {
          i++
        } else if (c === SOLIDUS || c === GREATER_THAN) {
          state = 'AFTER_ATTRIBUTE_NAME'
        } else {
          // A `=` here starts the name.
          attrName = c === EQUALS ? '=' : ''
          if (c === EQUALS) i++
          state = 'ATTRIBUTE_NAME'
        }
        break
      case 'ATTRIBUTE_NAME':
        if (isTagWhitespace(c) || c === SOLIDUS || c === GREATER_THAN) {
          leaveAttrName(i)
          state = 'AFTER_ATTRIBUTE_NAME'
        } else if (c === EQUALS) {
          leaveAttrName(i)
          state = 'BEFORE_ATTRIBUTE_VALUE'
          i++
        } else {
          attrName += nameChar(c)
          i++
        }
        break
      case 'AFTER_ATTRIBUTE_NAME':
        if (isTagWhitespace(c)) {
          i++
        } else if (c === SOLIDUS) {
          state = 'SELF_CLOSING_START_TAG'
          i++
        } else if (c === EQUALS) {
          state = 'BEFORE_ATTRIBUTE_VALUE'
          i++
        } else if (c === GREATER_THAN) {
          emit = true
          i++
        } else {
          attrName = ''
          state = 'ATTRIBUTE_NAME'
        }
        break
      case 'BEFORE_ATTRIBUTE_VALUE':
        if (isTagWhitespace(c)) {
          i++
        } else if (c === QUOTATION || c === APOSTROPHE) {
          state =
            c === QUOTATION ? 'ATTRIBUTE_VALUE_DOUBLE_QUOTED' : 'ATTRIBUTE_VALUE_SINGLE_QUOTED'
          valueStart = ++i
        } else if (c === GREATER_THAN) {
          missingValue = true
          emit = true
          i++
        } else {
          state = 'ATTRIBUTE_VALUE_UNQUOTED'
          valueStart = i
        }
        break
      case 'ATTRIBUTE_VALUE_DOUBLE_QUOTED':
      case 'ATTRIBUTE_VALUE_SINGLE_QUOTED':
        if (c === (state === 'ATTRIBUTE_VALUE_DOUBLE_QUOTED' ? QUOTATION : APOSTROPHE)) {
          leaveAttrValue(i)
          state = 'AFTER_ATTRIBUTE_VALUE_QUOTED'
        }
        i++
        break
      case 'ATTRIBUTE_VALUE_UNQUOTED':
        if (isTagWhitespace(c) || c === GREATER_THAN) {
          leaveAttrValue(i)
          attrsEnd = i
          if (c === GREATER_THAN) emit = true
          else state = 'BEFORE_ATTRIBUTE_NAME'
        }
        i++
        break
      case 'AFTER_ATTRIBUTE_VALUE_QUOTED':
        attrsEnd = i
        if (isTagWhitespace(c)) {
          state = 'BEFORE_ATTRIBUTE_NAME'
          i++
        } else if (c === SOLIDUS) {
          state = 'SELF_CLOSING_START_TAG'
          i++
        } else if (c === GREATER_THAN) {
          emit = true
          i++
        } else {
          state = 'BEFORE_ATTRIBUTE_NAME'
        }
        break
      case 'SELF_CLOSING_START_TAG':
        if (c === GREATER_THAN) {
          selfClosing = true
          emit = true
          i++
        } else {
          state = 'BEFORE_ATTRIBUTE_NAME'
        }
        break

      case 'BOGUS_COMMENT':
        if (c === GREATER_THAN) state = 'DATA'
        i++
        break
      case 'MARKUP_DECLARATION_OPEN':
        if (html.startsWith('--', i)) {
          state = 'COMMENT_START'
          i += 2
        } else if (startsWithAsciiCaseInsensitive(html, i, 'doctype')) {
          state = 'DOCTYPE'
          i += 7
        } else if (html.startsWith('[CDATA[', i)) {
          // A CDATA section only in foreign content, else a comment.
          state = feedback.inForeignContent ? 'CDATA_SECTION' : 'BOGUS_COMMENT'
          i += 7
        } else {
          state = 'BOGUS_COMMENT'
        }
        break
      case 'COMMENT_START':
        if (c === HYPHEN) {
          state = 'COMMENT_START_DASH'
          i++
        } else if (c === GREATER_THAN) {
          state = 'DATA' // `<!-->`
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT_START_DASH':
        if (c === HYPHEN) {
          state = 'COMMENT_END'
          i++
        } else if (c === GREATER_THAN) {
          state = 'DATA' // `<!--->`
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT':
        if (c === HYPHEN) state = 'COMMENT_END_DASH'
        else if (c === LESS_THAN) state = 'COMMENT_LESS_THAN_SIGN'
        i++
        break
      case 'COMMENT_LESS_THAN_SIGN':
        if (c === EXCLAMATION) {
          state = 'COMMENT_LESS_THAN_SIGN_BANG'
          i++
        } else if (c === LESS_THAN) {
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT_LESS_THAN_SIGN_BANG':
        if (c === HYPHEN) {
          state = 'COMMENT_LESS_THAN_SIGN_BANG_DASH'
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT_LESS_THAN_SIGN_BANG_DASH':
        if (c === HYPHEN) {
          state = 'COMMENT_LESS_THAN_SIGN_BANG_DASH_DASH'
          i++
        } else {
          state = 'COMMENT_END_DASH'
        }
        break
      case 'COMMENT_LESS_THAN_SIGN_BANG_DASH_DASH':
        state = 'COMMENT_END'
        break
      case 'COMMENT_END_DASH':
        if (c === HYPHEN) {
          state = 'COMMENT_END'
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT_END':
        if (c === GREATER_THAN) {
          state = 'DATA'
          i++
        } else if (c === EXCLAMATION) {
          state = 'COMMENT_END_BANG'
          i++
        } else if (c === HYPHEN) {
          i++
        } else {
          state = 'COMMENT'
        }
        break
      case 'COMMENT_END_BANG':
        if (c === HYPHEN) {
          state = 'COMMENT_END_DASH'
          i++
        } else if (c === GREATER_THAN) {
          state = 'DATA' // `--!>`
          i++
        } else {
          state = 'COMMENT'
        }
        break

      case 'DOCTYPE':
        // Every DOCTYPE state ends the doctype at a `>`, even in a quoted
        // identifier, and none reads a tag.
        if (c === GREATER_THAN) state = 'DATA'
        i++
        break

      case 'CDATA_SECTION':
        if (c === RIGHT_BRACKET) state = 'CDATA_SECTION_BRACKET'
        i++
        break
      case 'CDATA_SECTION_BRACKET':
        if (c === RIGHT_BRACKET) {
          state = 'CDATA_SECTION_END'
          i++
        } else {
          state = 'CDATA_SECTION'
        }
        break
      case 'CDATA_SECTION_END':
        if (c === GREATER_THAN) {
          state = 'DATA'
          i++
        } else if (c === RIGHT_BRACKET) {
          i++
        } else {
          state = 'CDATA_SECTION'
        }
        break
    }

    // Tokenizer.emitCurrentTagToken, then what the feedback does with the tag.
    if (emit) {
      state = 'DATA'
      if (!isStartTag) {
        feedback.onEndTag(tagName)
      } else {
        // `i` is past the `>` that emits the tag.
        const end = missingValue ? nameEnd : attrsEnd
        if (visit({ name: tagName, attrs, start: tagStart, attrsEnd: end, end: i })) return
        lastStartTagName = tagName
        state = feedback.onStartTag(tagName, attrs, selfClosing) ?? state
      }
    }
  }
}

type State =
  | 'DATA'
  | 'RCDATA'
  | 'RAWTEXT'
  | 'SCRIPT_DATA'
  | 'PLAINTEXT'
  | 'TAG_OPEN'
  | 'END_TAG_OPEN'
  | 'TAG_NAME'
  | 'RCDATA_LESS_THAN_SIGN'
  | 'RCDATA_END_TAG_OPEN'
  | 'RCDATA_END_TAG_NAME'
  | 'RAWTEXT_LESS_THAN_SIGN'
  | 'RAWTEXT_END_TAG_OPEN'
  | 'RAWTEXT_END_TAG_NAME'
  | 'SCRIPT_DATA_LESS_THAN_SIGN'
  | 'SCRIPT_DATA_END_TAG_OPEN'
  | 'SCRIPT_DATA_END_TAG_NAME'
  | 'SCRIPT_DATA_ESCAPE_START'
  | 'SCRIPT_DATA_ESCAPE_START_DASH'
  | 'SCRIPT_DATA_ESCAPED'
  | 'SCRIPT_DATA_ESCAPED_DASH'
  | 'SCRIPT_DATA_ESCAPED_DASH_DASH'
  | 'SCRIPT_DATA_ESCAPED_LESS_THAN_SIGN'
  | 'SCRIPT_DATA_ESCAPED_END_TAG_OPEN'
  | 'SCRIPT_DATA_ESCAPED_END_TAG_NAME'
  | 'SCRIPT_DATA_DOUBLE_ESCAPE_START'
  | 'SCRIPT_DATA_DOUBLE_ESCAPED'
  | 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH'
  | 'SCRIPT_DATA_DOUBLE_ESCAPED_DASH_DASH'
  | 'SCRIPT_DATA_DOUBLE_ESCAPED_LESS_THAN_SIGN'
  | 'SCRIPT_DATA_DOUBLE_ESCAPE_END'
  | 'BEFORE_ATTRIBUTE_NAME'
  | 'ATTRIBUTE_NAME'
  | 'AFTER_ATTRIBUTE_NAME'
  | 'BEFORE_ATTRIBUTE_VALUE'
  | 'ATTRIBUTE_VALUE_DOUBLE_QUOTED'
  | 'ATTRIBUTE_VALUE_SINGLE_QUOTED'
  | 'ATTRIBUTE_VALUE_UNQUOTED'
  | 'AFTER_ATTRIBUTE_VALUE_QUOTED'
  | 'SELF_CLOSING_START_TAG'
  | 'BOGUS_COMMENT'
  | 'MARKUP_DECLARATION_OPEN'
  | 'COMMENT_START'
  | 'COMMENT_START_DASH'
  | 'COMMENT'
  | 'COMMENT_LESS_THAN_SIGN'
  | 'COMMENT_LESS_THAN_SIGN_BANG'
  | 'COMMENT_LESS_THAN_SIGN_BANG_DASH'
  | 'COMMENT_LESS_THAN_SIGN_BANG_DASH_DASH'
  | 'COMMENT_END_DASH'
  | 'COMMENT_END'
  | 'COMMENT_END_BANG'
  | 'DOCTYPE'
  | 'CDATA_SECTION'
  | 'CDATA_SECTION_BRACKET'
  | 'CDATA_SECTION_END'

type Namespace = 'html' | 'svg' | 'math'

/**
 * parse5-sax-parser's ParserFeedbackSimulator: the namespace frames that tree
 * construction would open, kept as far as they decide whether a start tag puts
 * the tokenizer in a text state and whether `<![CDATA[` starts a CDATA section.
 */
class ParserFeedback {
  namespaces: Namespace[] = []
  /** The name of the tag that opened each frame; its end tag closes the frame. */
  frameTags: string[] = []
  /**
   * Above 0 while the current node is the element that opened the last frame;
   * each further count is a frame below whose element is the parent of the
   * next frame's.
   */
  directFrames = 0
  inForeignContent = false

  constructor() {
    this.enter('html', '')
  }

  enter(namespace: Namespace, tagName: string) {
    this.namespaces.push(namespace)
    this.frameTags.push(tagName)
    this.directFrames++
    this.inForeignContent = namespace !== 'html'
  }

  leave() {
    this.namespaces.pop()
    this.frameTags.pop()
    if (this.directFrames > 0) this.directFrames--
    this.inForeignContent = this.namespaces[this.namespaces.length - 1] !== 'html'
  }

  /** The tokenizer state for the content of the element, if the tag changes it. */
  onStartTag(tagName: string, attrs: Map<string, string>, selfClosing: boolean): State | undefined {
    const frames = this.namespaces.length
    const ns = this.namespaces[frames - 1]
    if (tagName === 'svg' || tagName === 'math') {
      // Foreign content keeps these in its namespace, except svg in
      // annotation-xml; parse5 guesses when the current node is unknown.
      const target = tagName
      if (ns === 'html' || ns === target) {
        this.enter(target, tagName)
      } else if (this.directFrames === 0) {
        this.enter(target, tagName)
        this.directFrames = 0
      }
    } else if (tagName === 'mglyph' || tagName === 'malignmark') {
      // A MathML text integration point keeps these children in MathML.
      if (
        this.directFrames > 0 &&
        this.namespaces[frames - 2] === 'math' &&
        MATHML_TEXT_INTEGRATION_POINTS.has(this.frameTags[frames - 1])
      ) {
        this.enter('math', tagName)
      }
    }

    let mode: State | undefined
    if (this.inForeignContent) {
      if (causesExit(tagName, attrs)) {
        while (this.inForeignContent) this.leave()
        this.directFrames = 0
      } else if (!selfClosing && this.namespaces.length === frames) {
        const currentNs = this.namespaces[frames - 1]
        if (isIntegrationPoint(tagName, currentNs, attrs)) this.enter('html', tagName)
        else this.directFrames = 0
      }
    } else {
      // An HTML element named like the integration point closes before it does.
      if (tagName === this.frameTags[frames - 1]) this.enter('html', tagName)
      else this.directFrames = 0
      mode = TEXT_STATES.get(tagName)
    }
    // A self-closing foreign element ends with its tag, and so does its frame.
    if (selfClosing && this.inForeignContent && this.namespaces.length > frames) this.leave()
    return mode
  }

  onEndTag(tagName: string) {
    const frames = this.frameTags.length
    if (!this.inForeignContent) {
      // Only the end tag of the element that opened the HTML frame closes it.
      if (tagName === this.frameTags[frames - 1]) this.leave()
      else this.directFrames = 0
    } else if (tagName === 'p' || tagName === 'br') {
      while (this.inForeignContent) this.leave()
    } else {
      // An mglyph or malignmark frame sits in its text integration point, so the
      // end tags of that element and of the frame below close it too.
      const tag = this.frameTags[frames - 1]
      const last = tag === 'mglyph' || tag === 'malignmark' ? frames - 3 : frames - 1
      let i = frames - 1
      while (i >= last && tagName !== this.frameTags[i]) i--
      if (i >= last) {
        while (this.frameTags.length > i) this.leave()
      } else {
        this.directFrames = 0
      }
    }
  }
}

// ParserFeedbackSimulator._ensureTokenizerMode, with scripting on.
const TEXT_STATES = new Map<string, State>([
  ['title', 'RCDATA'],
  ['textarea', 'RCDATA'],
  ['plaintext', 'PLAINTEXT'],
  ['script', 'SCRIPT_DATA'],
  ['style', 'RAWTEXT'],
  ['iframe', 'RAWTEXT'],
  ['xmp', 'RAWTEXT'],
  ['noembed', 'RAWTEXT'],
  ['noframes', 'RAWTEXT'],
  ['noscript', 'RAWTEXT'],
])

const MATHML_TEXT_INTEGRATION_POINTS = new Set(['mi', 'mo', 'mn', 'ms', 'mtext'])

// parse5 src/common/foreign-content.ts EXITS_FOREIGN_CONTENT.
const EXITS_FOREIGN_CONTENT = new Set([
  'b',
  'big',
  'blockquote',
  'body',
  'br',
  'center',
  'code',
  'dd',
  'div',
  'dl',
  'dt',
  'em',
  'embed',
  'h1',
  'h2',
  'h3',
  'h4',
  'h5',
  'h6',
  'head',
  'hr',
  'i',
  'img',
  'li',
  'listing',
  'menu',
  'meta',
  'nobr',
  'ol',
  'p',
  'pre',
  'ruby',
  's',
  'small',
  'span',
  'strong',
  'strike',
  'sub',
  'sup',
  'table',
  'tt',
  'u',
  'ul',
  'var',
])

function causesExit(tagName: string, attrs: Map<string, string>): boolean {
  return (
    EXITS_FOREIGN_CONTENT.has(tagName) ||
    (tagName === 'font' && (attrs.has('color') || attrs.has('size') || attrs.has('face')))
  )
}

// parse5 foreign-content.ts isIntegrationPoint, for the lowercase tag name.
function isIntegrationPoint(tagName: string, ns: Namespace, attrs: Map<string, string>): boolean {
  if (ns === 'svg') return tagName === 'foreignobject' || tagName === 'desc' || tagName === 'title'
  if (ns !== 'math') return false
  if (tagName === 'annotation-xml') {
    const encoding = attrs.get('encoding')
    if (encoding !== undefined) {
      const value = decodeReferences(encoding).toLowerCase()
      return value === 'text/html' || value === 'application/xhtml+xml'
    }
  }
  return MATHML_TEXT_INTEGRATION_POINTS.has(tagName)
}

/**
 * Decodes the character references of an attribute value as far as they can
 * make it `text/html` or `application/xhtml+xml`: numeric ones, and `&sol;` and
 * `&plus;`, the only named ones that decode to a letter, `/` or `+` (`&fjlig;`
 * is `fj`). Any other reference, or a code point the HTML decoder replaces,
 * leaves a character neither value has.
 */
function decodeReferences(value: string): string {
  return value.replace(
    /&(?:#[xX]([0-9a-fA-F]+);?|#([0-9]+);?|sol;|plus;)/g,
    (ref, hex?: string, decimal?: string) => {
      if (hex === undefined && decimal === undefined) return ref === '&sol;' ? '/' : '+'
      const code = hex === undefined ? Number(decimal) : Number.parseInt(hex, 16)
      return code > 0 && code < 0x80 ? String.fromCharCode(code) : '�'
    },
  )
}

const EXCLAMATION = 0x21
const QUOTATION = 0x22
const APOSTROPHE = 0x27
const HYPHEN = 0x2d
const SOLIDUS = 0x2f
const LESS_THAN = 0x3c
const EQUALS = 0x3d
const GREATER_THAN = 0x3e
const QUESTION = 0x3f
const RIGHT_BRACKET = 0x5d

// The whitespace of tag states: CR is read as LF before.
function isTagWhitespace(c: number): boolean {
  return c === 0x20 || c === 0x0a || c === 0x09 || c === 0x0c
}

function isAsciiLetter(c: number): boolean {
  return (c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a)
}

// A tag or attribute name character: ASCII lowercase, and NUL as U+FFFD.
function nameChar(c: number): string {
  if (c >= 0x41 && c <= 0x5a) return String.fromCharCode(c + 0x20)
  return c === 0 ? '�' : String.fromCharCode(c)
}

// Preprocessor.startsWith(pattern, false) for a lowercase ASCII `pattern`.
function startsWithAsciiCaseInsensitive(html: string, i: number, pattern: string): boolean {
  if (i + pattern.length > html.length) return false
  for (let k = 0; k < pattern.length; k++) {
    let c = html.charCodeAt(i + k)
    if (c >= 0x41 && c <= 0x5a) c += 0x20
    if (c !== pattern.charCodeAt(k)) return false
  }
  return true
}

// `script` and a character that ends it, in the script data double escape states.
function isScriptAt(html: string, i: number): boolean {
  if (!startsWithAsciiCaseInsensitive(html, i, 'script')) return false
  const c = html.charCodeAt(i + 6)
  return isTagWhitespace(c) || c === SOLIDUS || c === GREATER_THAN
}
