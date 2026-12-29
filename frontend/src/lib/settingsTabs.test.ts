import { describe, expect, it } from 'vitest'
import { dirtyTabs, tabFromHash, TABS } from './settingsTabs'

describe('tabFromHash', () => {
  it('reads the sub-path', () => {
    expect(tabFromHash('#/settings/dictation')).toBe('dictation')
    expect(tabFromHash('#/settings/transcription')).toBe('transcription')
    expect(tabFromHash('#/settings/autorecord')).toBe('autorecord')
    expect(tabFromHash('#/settings/shortcuts')).toBe('shortcuts')
    expect(tabFromHash('#/settings/general')).toBe('general')
  })
  it('defaults to recording', () => {
    expect(tabFromHash('#/settings')).toBe('recording')
    expect(tabFromHash('#/settings/nope')).toBe('recording')
    expect(tabFromHash('')).toBe('recording')
  })
  it('lists every section once, Recording first', () => {
    expect(TABS.map((t) => t.id)).toEqual(['recording', 'autorecord', 'dictation', 'transcription', 'summaries', 'services', 'shortcuts', 'general'])
    expect(tabFromHash('#/settings/services')).toBe('services')
  })
  it('gives every section a label and a description', () => {
    for (const t of TABS) {
      expect(t.label).not.toBe('')
      expect(t.description).not.toBe('')
    }
  })
})

describe('dirtyTabs', () => {
  const base = {
    capture_mode: 'both',
    output_dir: 'C:/rec',
    auto_record: true,
    trigger_apps: ['Teams'],
    release_grace_secs: 10,
    min_duration_secs: 30,
    hotkeys: { start_stop: 'ctrl+alt+R', dictation: 'ctrl+alt+D' },
    start_with_windows: true,
    dictation: { enabled: true, noise_margin_db: 10 },
    transcription: { service: 'local' },
    summary: { service: '' },
    connections: [{ id: 'a', base_url: '' }],
  }
  const edit = (f: (c: typeof base) => void) => {
    const c = structuredClone(base)
    f(c)
    return c
  }

  it('is empty when nothing changed', () => {
    expect(dirtyTabs(base, structuredClone(base))).toEqual(new Set())
  })
  it('puts each field under its section', () => {
    expect(dirtyTabs(base, edit((c) => (c.capture_mode = 'mic')))).toEqual(new Set(['recording']))
    expect(dirtyTabs(base, edit((c) => (c.output_dir = 'D:/rec')))).toEqual(new Set(['recording']))
    expect(dirtyTabs(base, edit((c) => (c.dictation.noise_margin_db = 12)))).toEqual(new Set(['dictation']))
    expect(dirtyTabs(base, edit((c) => (c.transcription.service = 'a')))).toEqual(new Set(['transcription']))
    expect(dirtyTabs(base, edit((c) => (c.summary.service = 'l')))).toEqual(new Set(['summaries']))
    expect(dirtyTabs(base, edit((c) => (c.connections[0].base_url = 'http://x/v1')))).toEqual(new Set(['services']))
    expect(dirtyTabs(base, edit((c) => (c.start_with_windows = false)))).toEqual(new Set(['general']))
  })
  it('puts the auto-record fields under Auto-record', () => {
    expect(dirtyTabs(base, edit((c) => (c.auto_record = false)))).toEqual(new Set(['autorecord']))
    expect(dirtyTabs(base, edit((c) => (c.trigger_apps = ['Zoom'])))).toEqual(new Set(['autorecord']))
    expect(dirtyTabs(base, edit((c) => (c.release_grace_secs = 20)))).toEqual(new Set(['autorecord']))
    expect(dirtyTabs(base, edit((c) => (c.min_duration_secs = 0)))).toEqual(new Set(['autorecord']))
  })
  it('puts every hotkey under Shortcuts', () => {
    expect(dirtyTabs(base, edit((c) => (c.hotkeys.start_stop = 'F9')))).toEqual(new Set(['shortcuts']))
    expect(dirtyTabs(base, edit((c) => (c.hotkeys.dictation = 'F8')))).toEqual(new Set(['shortcuts']))
  })
  it('handles a missing side', () => {
    expect(dirtyTabs(null, base)).toEqual(new Set())
  })
})
