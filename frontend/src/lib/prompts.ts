// The prompts a summary can be made with (backend/recorder/src/prompts.rs keeps them).

/** `GET /api/prompts` item. `made`: the recording asked about has a summary from it. */
export type Prompt = { id: string; name: string; about: string; text: string; builtin: boolean; edited: boolean; made: boolean }

/** What the editor holds; an empty `id` is a new prompt. */
export type Draft = { id: string; name: string; text: string }

export const NEW_DRAFT: Draft = { id: '', name: '', text: '' }

/** The details a prompt can use besides the attendees; the user's own may use any. */
export function fieldsFor(p: Prompt): { absent: boolean; subject: boolean } {
  return { absent: !p.builtin || p.id === 'email' || p.id === 'minutes', subject: !p.builtin || p.id === 'email' }
}

export const draftOf = (p: Prompt): Draft => ({ id: p.id, name: p.name, text: p.text })

export const canSave = (d: Draft): boolean => !!d.name.trim() && !!d.text.trim()

/** Whether the draft differs from the prompt it was opened from (null = a new one). */
export function changed(d: Draft, from: Prompt | null): boolean {
  const was = from ? draftOf(from) : NEW_DRAFT
  return d.name !== was.name || d.text !== was.text
}

export const pick = (prompts: Prompt[], wanted: string | null): Prompt | null => prompts.find((p) => p.id === wanted) ?? prompts[0] ?? null

const KEY = 'audcap.prompt'

/** The prompt used last, kept per window like the theme. */
export function lastPrompt(): string | null {
  try {
    return localStorage.getItem(KEY)
  } catch {
    return null
  }
}

export function rememberPrompt(id: string) {
  try {
    localStorage.setItem(KEY, id)
  } catch {
    // not kept; the first prompt is picked next time
  }
}
