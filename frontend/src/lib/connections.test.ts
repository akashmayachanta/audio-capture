import { describe, expect, it } from 'vitest'
import type { Connection } from './api'
import { addService, choices, duplicateService, newId, PRESETS, problem, recordingsRoute, summaryAfterAdd, summaryProblem, usedBy } from './connections'

const conn = (id: string, kind: string, base_url = 'http://x/v1', model = 'm'): Connection => ({
  id,
  name: id.toUpperCase(),
  kind,
  base_url,
  api_key: '',
  model,
  language: 'en',
  config_dir: '',
  thinking: '',
  stream: false,
})
const preset = (key: string) => PRESETS.find((p) => p.key === key)!

describe('newId', () => {
  it('slugs the name and never clashes', () => {
    expect(newId('Whisper Max', [])).toBe('whisper-max')
    expect(newId('Groq', ['groq'])).toBe('groq-2')
    expect(newId('Groq', ['groq', 'groq-2'])).toBe('groq-3')
  })
  it('is never empty and never local', () => {
    expect(newId('???', [])).toBe('service')
    expect(newId('Local', [])).toBe('local-2')
  })
})

describe('presets', () => {
  it('fill the kind, address and model', () => {
    expect(preset('groq').make()).toMatchObject({ name: 'Groq', kind: 'http', base_url: 'https://api.groq.com/openai/v1', model: 'whisper-large-v3-turbo', language: 'en' })
    expect(preset('openai').make()).toMatchObject({ name: 'OpenAI', kind: 'http', base_url: 'https://api.openai.com/v1', model: 'whisper-1' })
    expect(preset('office-ws').make()).toMatchObject({ name: 'Office speech service', kind: 'ws', base_url: '', model: '' })
    expect(preset('claude').make()).toMatchObject({ name: 'Claude', kind: 'claude', config_dir: '' })
    expect(preset('http').make()).toMatchObject({ name: 'Speech server', kind: 'http', model: 'faster-whisper-large-v3' })
    expect(preset('llm').make()).toMatchObject({ name: 'LLM', kind: 'llm', base_url: '', model: '', thinking: '', stream: false })
    expect(PRESETS.map((p) => p.label)).toEqual(['Groq', 'OpenAI', 'Office speech service (WebSocket)', 'Claude', 'Other OpenAI-compatible server', 'LLM for summaries (OpenAI-compatible)'])
  })
})

describe('addService', () => {
  it('gives each one a unique name and id', () => {
    const one = addService([], preset('groq'))
    const two = addService(one, preset('groq'))
    expect(two.map((c) => [c.id, c.name])).toEqual([
      ['groq', 'Groq'],
      ['groq-2', 'Groq 2'],
    ])
    expect(two[1].base_url).toBe('https://api.groq.com/openai/v1')
  })
})

describe('duplicateService', () => {
  it('copies every field with a new name and id', () => {
    const list = [{ ...conn('dg', 'deepgram'), region: 'eu' }]
    const out = duplicateService(list, 'dg')
    expect(out).toHaveLength(2)
    expect(out[1]).toEqual({ ...list[0], id: 'dg-copy', name: 'DG copy' })
  })
  it('works on Svelte state (proxies cannot be structured-cloned)', () => {
    const list = [new Proxy({ ...conn('a', 'http'), region: 'eu' }, {})]
    const out = duplicateService(list, 'a')
    expect(out[1]).toEqual({ ...conn('a', 'http'), region: 'eu', id: 'a-copy', name: 'A copy' })
  })
})

describe('choices', () => {
  const list = [conn('h', 'http'), conn('w', 'ws'), conn('c', 'claude'), conn('dg', 'deepgram'), conn('l', 'llm')]
  it('start with This PC and label the kind', () => {
    expect(choices(list, 'dictation', 'local')).toEqual([
      { value: 'local', label: 'This PC' },
      { value: 'h', label: 'H (HTTP)' },
      { value: 'w', label: 'W (WebSocket)' },
      { value: 'c', label: 'C (Claude)' },
    ])
  })
  it('only offer what can transcribe a recording', () => {
    expect(choices(list, 'recordings', 'local').map((c) => c.value)).toEqual(['local', 'h'])
  })
  it('offer only LLMs for summaries, or none', () => {
    expect(choices(list, 'summary', '')).toEqual([
      { value: '', label: 'None' },
      { value: 'l', label: 'L (LLM)' },
    ])
    expect(choices(list, 'summary', 'gone').at(-1)).toEqual({ value: 'gone', label: 'Deleted service' })
  })
  it('keep a deleted choice visible', () => {
    expect(choices(list, 'recordings', 'gone').at(-1)).toEqual({ value: 'gone', label: 'Deleted service' })
  })
})

describe('usedBy', () => {
  it('follows the id, not the name', () => {
    const cfg = { dictation: { service: 'a' }, transcription: { service: 'local' }, summary: { service: 'l' } }
    expect(usedBy(cfg, 'l')).toEqual(['Summaries'])
    expect(usedBy(cfg, 'a')).toEqual(['Dictation'])
    const renamed = { ...conn('a', 'http'), name: 'New name' }
    expect(usedBy(cfg, renamed.id)).toEqual(['Dictation'])
    expect(usedBy({ dictation: { service: 'a' }, transcription: { service: 'a' }, summary: { service: '' } }, 'a')).toEqual(['Dictation', 'Transcription'])
    expect(usedBy(cfg, 'b')).toEqual([])
  })
})

describe('problem', () => {
  const named = (c: Connection) => problem({ ...c, name: 'A' })
  it('matches the backend', () => {
    expect(named(conn('a', 'http', ''))).toBe('Set the address of “A” in Settings → Services.')
    expect(named(conn('a', 'http', 'http://x/v1', ''))).toBe('Set the model name of “A” in Settings → Services.')
    expect(named(conn('a', 'http'))).toBeNull()
    expect(named(conn('a', 'ws', ''))).toBe('Set the address of “A” in Settings → Services.')
    expect(named(conn('a', 'ws', 'http://x/v1', ''))).toBeNull()
    expect(named(conn('a', 'claude', ''))).toBeNull()
    expect(named(conn('a', 'llm', ''))).toBe('Set the address of “A” in Settings → Services.')
    expect(named(conn('a', 'llm', 'http://x/v1', ''))).toBe('Set the model name of “A” in Settings → Services.')
    expect(named(conn('a', 'llm'))).toBeNull()
    expect(named(conn('a', 'deepgram'))).toBe('“A” needs a newer version of AudCap.')
  })
})

describe('summaries', () => {
  const list = [conn('h', 'http'), conn('l', 'llm'), conn('bad', 'llm', '')]
  const why = (service: string) => summaryProblem({ connections: list, summary: { service } })
  it('say why they can not be made (same texts as the backend)', () => {
    expect(why('l')).toBe('')
    expect(why('')).toBe('Add an LLM in Settings → Services, then pick it in Settings → Summaries.')
    expect(why('gone')).toBe('The service “gone” no longer exists. Pick another in Settings → Summaries.')
    expect(why('h')).toBe("“H” can't write summaries. Pick another in Settings → Summaries.")
    expect(why('bad')).toBe('Set the address of “BAD” in Settings → Services.')
  })
  it('use the first LLM added, and keep a choice already made', () => {
    expect(summaryAfterAdd('', [conn('h', 'http'), conn('l', 'llm')])).toBe('l')
    expect(summaryAfterAdd('l', [conn('l', 'llm'), conn('l2', 'llm')])).toBe('l')
    expect(summaryAfterAdd('', [conn('l', 'llm'), conn('h', 'http')])).toBe('')
  })
})

describe('recordingsRoute', () => {
  const list = [conn('h', 'http'), conn('w', 'ws'), conn('bad', 'http', '')]
  const route = (service: string) => recordingsRoute({ connections: list, transcription: { service } })
  it('is local for This PC', () => {
    expect(route('local')).toEqual({ uses: 'local', name: '', problem: '' })
  })
  it('is the api for an http service, with its problem', () => {
    expect(route('h')).toEqual({ uses: 'api', name: 'H', problem: '' })
    expect(route('bad')).toEqual({ uses: 'api', name: 'BAD', problem: 'Set the address of “BAD” in Settings → Services.' })
  })
  it('says why a choice can not transcribe (same texts as the backend)', () => {
    expect(route('w').problem).toBe("“W” can't transcribe recordings. Pick another in Settings → Transcription.")
    expect(route('gone').problem).toBe('The service “gone” no longer exists. Pick another in Settings → Transcription.')
  })
})
