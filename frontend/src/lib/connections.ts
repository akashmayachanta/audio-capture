// Speech services set up on the Services tab, and the choices Dictation and
// Transcription offer. Mirrors backend/recorder/src/connections.rs.

import type { Config, Connection } from './api'

/** The service value for the transcriber on this PC. Never a connection id. */
export const LOCAL = 'local'

export type Feature = 'dictation' | 'recordings' | 'summary'
type KnownKind = 'http' | 'ws' | 'claude' | 'llm'

export const KINDS: Record<KnownKind, { label: string } & Record<Feature, boolean>> = {
  http: { label: 'HTTP', recordings: true, dictation: true, summary: false },
  ws: { label: 'WebSocket', recordings: false, dictation: true, summary: false },
  claude: { label: 'Claude', recordings: false, dictation: true, summary: false },
  /** OpenAI-compatible chat: no speech to text. */
  llm: { label: 'LLM', recordings: false, dictation: false, summary: true },
}

export const kindOf = (c: Connection) => (c.kind in KINDS ? KINDS[c.kind as KnownKind] : null)

/** A connection's known fields, without the id (`Omit` on `Connection` would lose them to its index signature). */
export type NewConnection = Pick<Connection, 'name' | 'kind' | 'base_url' | 'api_key' | 'model' | 'language' | 'config_dir' | 'thinking' | 'stream'>
export type Preset = { key: 'groq' | 'openai' | 'office-ws' | 'claude' | 'http' | 'llm'; label: string; make: () => NewConnection }

const blank = { base_url: '', api_key: '', model: '', language: 'en', config_dir: '', thinking: '', stream: false }

export const PRESETS: Preset[] = [
  { key: 'groq', label: 'Groq', make: () => ({ ...blank, name: 'Groq', kind: 'http', base_url: 'https://api.groq.com/openai/v1', model: 'whisper-large-v3-turbo' }) },
  { key: 'openai', label: 'OpenAI', make: () => ({ ...blank, name: 'OpenAI', kind: 'http', base_url: 'https://api.openai.com/v1', model: 'whisper-1' }) },
  { key: 'office-ws', label: 'Office speech service (WebSocket)', make: () => ({ ...blank, name: 'Office speech service', kind: 'ws' }) },
  { key: 'claude', label: 'Claude', make: () => ({ ...blank, name: 'Claude', kind: 'claude', language: '' }) },
  { key: 'http', label: 'Other OpenAI-compatible server', make: () => ({ ...blank, name: 'Speech server', kind: 'http', model: 'faster-whisper-large-v3' }) },
  { key: 'llm', label: 'LLM for summaries (OpenAI-compatible)', make: () => ({ ...blank, name: 'LLM', kind: 'llm', language: '' }) },
]

/** A stable id from the name: lowercase with dashes, never empty, never `local`, never taken. */
export function newId(name: string, taken: string[]): string {
  const base =
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '') || 'service'
  const used = new Set([...taken, LOCAL])
  if (!used.has(base)) return base
  for (let n = 2; ; n++) if (!used.has(`${base}-${n}`)) return `${base}-${n}`
}

function uniqueName(name: string, list: Connection[]): string {
  const names = new Set(list.map((c) => c.name))
  if (!names.has(name)) return name
  for (let n = 2; ; n++) if (!names.has(`${name} ${n}`)) return `${name} ${n}`
}

export function addService(list: Connection[], preset: Preset): Connection[] {
  const made = preset.make()
  const name = uniqueName(made.name, list)
  return [...list, { ...made, name, id: newId(name, list.map((c) => c.id)) }]
}

export function duplicateService(list: Connection[], id: string): Connection[] {
  const from = list.find((c) => c.id === id)
  if (!from) return list
  const name = uniqueName(`${from.name} copy`, list)
  // A JSON copy, not structuredClone: list items are Svelte state proxies, which can't be cloned.
  const copy = JSON.parse(JSON.stringify(from)) as Connection
  return [...list, { ...copy, name, id: newId(name, list.map((c) => c.id)) }]
}

/** The dropdown for a feature: This PC (summaries: None), then each service that can do it. */
export function choices(list: Connection[], feature: Feature, current: string): { value: string; label: string }[] {
  const none = feature === 'summary' ? { value: '', label: 'None' } : { value: LOCAL, label: 'This PC' }
  const out = [none]
  for (const c of list) {
    const k = kindOf(c)
    if (k?.[feature]) out.push({ value: c.id, label: `${c.name} (${k.label})` })
  }
  if (current !== none.value && !list.some((c) => c.id === current)) out.push({ value: current, label: 'Deleted service' })
  return out
}

type User = 'Dictation' | 'Transcription' | 'Summaries'

export function usedBy(cfg: { dictation: Pick<Config['dictation'], 'service'> } & Pick<Config, 'transcription' | 'summary'>, id: string): User[] {
  const out: User[] = []
  if (cfg.dictation.service === id) out.push('Dictation')
  if (cfg.transcription.service === id) out.push('Transcription')
  if (cfg.summary.service === id) out.push('Summaries')
  return out
}

/** Why it can't be used yet; null = ready. The same texts as `Connection::problem`. */
export function problem(c: Connection): string | null {
  const url = c.base_url.trim()
  if (!kindOf(c)) return `“${c.name}” needs a newer version of AudCap.`
  if ((c.kind === 'http' || c.kind === 'ws' || c.kind === 'llm') && !url) return `Set the address of “${c.name}” in Settings → Services.`
  if ((c.kind === 'http' || c.kind === 'llm') && !c.model.trim()) return `Set the model name of “${c.name}” in Settings → Services.`
  return null
}

/** Why Summarize can't be used; '' = ready. The same texts as `summary_connection` in connections.rs. */
export function summaryProblem(cfg: Pick<Config, 'connections' | 'summary'>): string {
  const id = cfg.summary.service
  if (!id) return 'Add an LLM in Settings → Services, then pick it in Settings → Summaries.'
  const c = cfg.connections.find((x) => x.id === id)
  if (!c) return `The service “${id}” no longer exists. Pick another in Settings → Summaries.`
  if (!kindOf(c)?.summary) return `“${c.name}” can't write summaries. Pick another in Settings → Summaries.`
  return problem(c) ?? ''
}

/** The summary service after a service was added at the end of `list`: a first LLM is picked by itself. */
export function summaryAfterAdd(current: string, list: Connection[]): string {
  const added = list.at(-1)
  return !current && added?.kind === 'llm' ? added.id : current
}

/**
 * What Transcribe on the Recordings page does, from the config alone (mirrors `recordings_route`
 * in connections.rs), so the window knows it even when the tray's web server is off.
 * `problem` is non-empty when the chosen service can't be used yet.
 */
export function recordingsRoute(cfg: Pick<Config, 'connections' | 'transcription'>): { uses: 'local' | 'api'; name: string; problem: string } {
  const id = cfg.transcription.service
  if (id === LOCAL) return { uses: 'local', name: '', problem: '' }
  const c = cfg.connections.find((x) => x.id === id)
  if (!c) return { uses: 'api', name: '', problem: `The service “${id}” no longer exists. Pick another in Settings → Transcription.` }
  if (!kindOf(c)?.recordings) return { uses: 'api', name: c.name, problem: `“${c.name}” can't transcribe recordings. Pick another in Settings → Transcription.` }
  return { uses: 'api', name: c.name, problem: problem(c) ?? '' }
}
