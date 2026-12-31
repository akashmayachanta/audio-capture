import type { Language, ModelDownload } from './api'

/** The Language dropdown for This PC; the current one stays selectable even when the list lacks it. */
export function languageOptions(list: Language[], current: string): { value: string; label: string }[] {
  const options = list.map((l) => ({
    value: l.code === current.toLowerCase() ? current : l.code,
    label: l.installed ? l.label : `${l.label} (download)`,
  }))
  return options.some((o) => o.value === current) ? options : [...options, { value: current, label: current }]
}

export type LanguageState =
  | { is: 'ready' }
  | { is: 'downloading'; percent: number }
  /** `busy`: another language is downloading. */
  | { is: 'missing'; mb: number; error: string; busy: boolean }

/** What the row under the dropdown shows for the chosen language. */
export function languageState(list: Language[], download: ModelDownload | null, code: string): LanguageState {
  const l = list.find((x) => x.code === code.toLowerCase())
  if (!l || l.installed) return { is: 'ready' }
  const mine = download?.language === l.code
  if (mine && download.running) return { is: 'downloading', percent: Math.round(download.progress * 100) }
  return { is: 'missing', mb: l.mb, error: mine ? download.error : '', busy: !!download?.running }
}
