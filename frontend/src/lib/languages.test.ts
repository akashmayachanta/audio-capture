import { describe, expect, it } from 'vitest'
import { languageOptions, languageState } from './languages'
import type { Language, ModelDownload } from './api'

const list: Language[] = [
  { code: 'en', label: 'English', installed: true, mb: 0 },
  { code: 'te', label: 'Telugu', installed: false, mb: 39 },
  { code: 'hi', label: 'Hindi', installed: true, mb: 32 },
]

describe('languageOptions', () => {
  it('says which languages need a download', () => {
    expect(languageOptions(list, 'en')).toEqual([
      { value: 'en', label: 'English' },
      { value: 'te', label: 'Telugu (download)' },
      { value: 'hi', label: 'Hindi' },
    ])
  })
  it('keeps the current language selectable: other spelling, set by hand, or the list not loaded yet', () => {
    expect(languageOptions(list, 'EN')[0]).toEqual({ value: 'EN', label: 'English' })
    expect(languageOptions(list, 'fi')).toContainEqual({ value: 'fi', label: 'fi' })
    expect(languageOptions([], 'en')).toEqual([{ value: 'en', label: 'en' }])
  })
})

describe('languageState', () => {
  const dl = (d: Partial<ModelDownload>): ModelDownload => ({ language: 'te', running: false, progress: 0, error: '', ...d })
  it('is ready when installed, or unknown to the list', () => {
    expect(languageState(list, null, 'hi')).toEqual({ is: 'ready' })
    expect(languageState(list, null, 'fi')).toEqual({ is: 'ready' })
  })
  it('offers, shows and retries a download', () => {
    expect(languageState(list, null, 'te')).toEqual({ is: 'missing', mb: 39, error: '', busy: false })
    expect(languageState(list, dl({ running: true, progress: 0.426 }), 'te')).toEqual({ is: 'downloading', percent: 43 })
    expect(languageState(list, dl({ error: 'offline' }), 'te')).toEqual({ is: 'missing', mb: 39, error: 'offline', busy: false })
  })
  it('waits for the download of another language', () => {
    expect(languageState(list, dl({ language: 'ja', running: true }), 'te')).toEqual({ is: 'missing', mb: 39, error: '', busy: true })
    expect(languageState(list, dl({ language: 'ja', error: 'offline' }), 'te')).toMatchObject({ error: '' })
  })
})
