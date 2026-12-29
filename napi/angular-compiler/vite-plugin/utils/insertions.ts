/** Texts to put into another one, each at its offset there, in ascending order. */
export type Insertions = readonly (readonly [at: number, text: string])[]

/** `text` with each of `added` at its offset. */
export function insertAll(text: string, added: Insertions): string {
  let result = ''
  let end = 0
  for (const [at, more] of added) {
    result += text.slice(end, at) + more
    end = at
  }
  return result + text.slice(end)
}
