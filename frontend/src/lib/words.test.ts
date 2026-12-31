import { describe, expect, it } from 'vitest'
import { MAX_WORDS, parseWords, wordsNote } from './words'

describe('parseWords', () => {
  it('takes one per line or separated by commas', () => {
    expect(parseWords('AudCap\nKubernetes, Grafana ,\n\n  Pull Request \r\n')).toEqual(['AudCap', 'Kubernetes', 'Grafana', 'Pull Request'])
    expect(parseWords(' \n , ')).toEqual([])
  })
  it('drops repeats and keeps the first spelling', () => {
    expect(parseWords('GraphQL\ngraphql\nÉlan\nélan')).toEqual(['GraphQL', 'Élan'])
  })
})

describe('wordsNote', () => {
  it('counts', () => {
    expect(wordsNote([])).toBe('')
    expect(wordsNote(['a'])).toBe('1 word')
    expect(wordsNote(['a', 'b'])).toBe('2 words')
  })
  it('says when the engine leaves some out', () => {
    const many = Array.from({ length: MAX_WORDS + 6 }, (_, i) => `w${i}`)
    expect(wordsNote(many.slice(6))).toBe('64 words')
    expect(wordsNote(many)).toBe('70 words: only the first 64 are used')
  })
})
