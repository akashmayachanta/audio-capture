/** The most custom words the engine takes (backend/tinyasr/src/context.rs). */
export const MAX_WORDS = 64

/** The Custom words box as a list: one per line or separated by commas, without repeats. */
export function parseWords(text: string): string[] {
  const seen = new Set<string>()
  return text
    .split(/[\n,]/)
    .map((w) => w.trim())
    .filter((w) => w && !seen.has(w.toLowerCase()) && seen.add(w.toLowerCase()))
}

/** The line under the box. */
export function wordsNote(words: string[]): string {
  if (!words.length) return ''
  const count = `${words.length} ${words.length === 1 ? 'word' : 'words'}`
  return words.length > MAX_WORDS ? `${count}: only the first ${MAX_WORDS} are used` : count
}
