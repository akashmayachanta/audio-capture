// Settings is split into sections, listed in the left menu; the section is the hash
// sub-path (#/settings/dictation), so the tray or a link can open one directly.

export type Tab = 'recording' | 'autorecord' | 'dictation' | 'transcription' | 'summaries' | 'services' | 'shortcuts' | 'general'

export const TABS: { id: Tab; label: string; description: string }[] = [
  { id: 'recording', label: 'Recording', description: 'What gets recorded, and where it is saved.' },
  { id: 'autorecord', label: 'Auto-record', description: 'Start recording when a meeting app starts using the microphone.' },
  { id: 'dictation', label: 'Dictation', description: 'Talk into any text field: your words are typed where the cursor is.' },
  { id: 'transcription', label: 'Transcription', description: 'What Transcribe on the Recordings page uses.' },
  { id: 'summaries', label: 'Summaries', description: 'The LLM that writes summaries, and what each kind of summary contains.' },
  { id: 'services', label: 'Services', description: 'Servers that turn speech into text, and LLMs that write summaries. Each feature picks one.' },
  { id: 'shortcuts', label: 'Shortcuts', description: 'Global shortcuts that work in any app, e.g. ctrl+alt+R.' },
  { id: 'general', label: 'General', description: 'Startup and appearance.' },
]

export function tabFromHash(hash: string): Tab {
  const sub = hash.startsWith('#/settings/') ? hash.slice('#/settings/'.length) : ''
  return TABS.find((t) => t.id === sub)?.id ?? 'recording'
}

/** The section each top-level config key is edited in; the rest is Recording. */
const TAB_OF: Record<string, Tab> = {
  auto_record: 'autorecord',
  trigger_apps: 'autorecord',
  release_grace_secs: 'autorecord',
  min_duration_secs: 'autorecord',
  dictation: 'dictation',
  transcription: 'transcription',
  summary: 'summaries',
  connections: 'services',
  hotkeys: 'shortcuts',
  start_with_windows: 'general',
}

/** Sections with unsaved edits (a dot in the menu). */
export function dirtyTabs(saved: object | null, edited: object | null): Set<Tab> {
  const out = new Set<Tab>()
  if (!saved || !edited) return out
  const a = saved as Record<string, unknown>
  const b = edited as Record<string, unknown>
  for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
    if (JSON.stringify(a[key]) !== JSON.stringify(b[key])) out.add(TAB_OF[key] ?? 'recording')
  }
  return out
}
