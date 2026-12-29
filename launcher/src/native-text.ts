import { nativeMessages } from './i18n'

// Rust writes an error as a chain, `Reading C:\x: Access denied`, and a notice as sentences
// put together. Each part is looked up by itself; a part nobody translated (what Windows
// answered, a path) stays as it came.

interface Pattern { parts: string[]; order: number[]; text: string }

let compiled: { from: Readonly<Record<string, string>>; patterns: Pattern[] } | undefined

function patterns(): Pattern[] {
  const from = nativeMessages()
  if (compiled?.from !== from) {
    const list = Object.entries(from).filter(([key]) => /\{\d\}/.test(key)).map(([key, text]) => ({
      parts: key.split(/\{\d\}/), order: [...key.matchAll(/\{(\d)\}/g)].map(match => Number(match[1])), text,
    }))
    const words = (pattern: Pattern) => pattern.parts.join('').length
    compiled = { from, patterns: list.sort((a, b) => words(b) - words(a)) }
  }
  return compiled.patterns
}

/** The values of `text` if it has the words of the pattern, each one not empty. */
function valuesOf(pattern: Pattern, text: string): string[] | undefined {
  const first = pattern.parts[0], last = pattern.parts[pattern.parts.length - 1]
  if (text.length < first.length + last.length || !text.startsWith(first) || !text.endsWith(last)) return undefined
  let rest = text.slice(first.length, text.length - last.length)
  const found: string[] = []
  for (const part of pattern.parts.slice(1, -1)) {
    const at = rest.indexOf(part, 1)
    if (at < 0) return undefined
    found.push(rest.slice(0, at))
    rest = rest.slice(at + part.length)
  }
  if (!rest) return undefined
  found.push(rest)
  const values: string[] = []
  pattern.order.forEach((index, at) => { values[index] = found[at] })
  return values
}

function whole(text: string, seen: Map<string, string | undefined>): string | undefined {
  const messages = nativeMessages()
  if (Object.hasOwn(messages, text)) return messages[text]
  for (const pattern of patterns()) {
    const values = valuesOf(pattern, text)
    if (values) return pattern.text.replace(/\{(\d)\}/g, (_key, index) => say(values[Number(index)], seen) ?? values[Number(index)])
  }
  return undefined
}

/** The Spanish of a message of the native side; undefined where it has none. */
export function nativeText(text: string): string | undefined {
  return Object.keys(nativeMessages()).length ? say(text, new Map()) : undefined
}

// Each tail is looked up once. A known part spans few marks, so a long text is not tried at every one.
const MARKS = 12

function say(text: string, seen: Map<string, string | undefined>): string | undefined {
  if (!text.trim()) return undefined
  if (seen.has(text)) return seen.get(text)
  const said = parts(text, seen)
  seen.set(text, said)
  return said
}

function parts(text: string, seen: Map<string, string | undefined>): string | undefined {
  const start = text.length - text.trimStart().length
  if (start) {
    const said = say(text.slice(start), seen)
    return said === undefined ? undefined : text.slice(0, start) + said
  }
  const known = whole(text, seen)
  if (known !== undefined) return known
  for (const mark of ['. ', ': ']) {
    let at = text.indexOf(mark)
    for (let tried = 0; at >= 0 && tried < MARKS; tried++, at = text.indexOf(mark, at + 1)) {
      const sentence = mark === '. '
      const head = text.slice(0, sentence ? at + 1 : at)
      const rest = text.slice(at + mark.length)
      const saidHead = whole(head, seen) ?? (sentence ? whole(text.slice(0, at), seen)?.concat('.') : undefined)
      const saidRest = say(rest, seen)
      if (saidHead !== undefined || saidRest !== undefined) return (saidHead ?? head) + (sentence ? ' ' : ': ') + (saidRest ?? rest)
    }
  }
  return undefined
}
