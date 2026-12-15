import { describe, expect, it } from 'vitest'
import { SPEECH_MODELS, speechLanguages } from './speech'

describe('speech API choices', () => {
  it('suggests large-v3 first', () => {
    expect(SPEECH_MODELS[0]).toBe('faster-whisper-large-v3')
  })

  it('lists English first, then Auto-detect (empty code)', () => {
    const list = speechLanguages('en')
    expect(list[0]).toEqual(['en', 'English'])
    expect(list[1]).toEqual(['', 'Auto-detect'])
  })

  it('keeps a language from config.toml that is not in the list', () => {
    const list = speechLanguages('mr')
    expect(list.at(-1)).toEqual(['mr', 'mr'])
    expect(speechLanguages('hi').filter(([c]) => c === 'hi')).toHaveLength(1)
  })
})
