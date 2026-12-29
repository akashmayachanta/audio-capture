import { describe, expect, it } from 'vitest'
import { canSave, changed, draftOf, fieldsFor, NEW_DRAFT, pick, type Prompt } from './prompts'

const prompt = (id: string, over: Partial<Prompt> = {}): Prompt => ({ id, name: id, about: '', text: 'x', builtin: true, edited: false, made: false, ...over })

describe('pick', () => {
  const all = [prompt('email'), prompt('minutes')]
  it('keeps the last choice, or falls back to the first prompt', () => {
    expect(pick(all, 'minutes')?.id).toBe('minutes')
    expect(pick(all, 'my-deleted')?.id).toBe('email')
    expect(pick(all, null)?.id).toBe('email')
    expect(pick([], 'email')).toBeNull()
  })
})

describe('fieldsFor', () => {
  it('asks only for what the prompt uses', () => {
    expect(fieldsFor(prompt('minutes'))).toEqual({ absent: true, subject: false })
    expect(fieldsFor(prompt('minutes-short'))).toEqual({ absent: false, subject: false })
    expect(fieldsFor(prompt('interview'))).toEqual({ absent: false, subject: false })
    expect(fieldsFor(prompt('my-email', { builtin: false }))).toEqual({ absent: true, subject: true })
  })
})

describe('drafts', () => {
  it('a prompt needs a name and a text', () => {
    expect(canSave(NEW_DRAFT)).toBe(false)
    expect(canSave({ id: '', name: 'a', text: ' ' })).toBe(false)
    expect(canSave({ id: '', name: 'a', text: 'b' })).toBe(true)
  })
  it('knows whether leaving would lose something', () => {
    const p = prompt('email')
    expect(changed(draftOf(p), p)).toBe(false)
    expect(changed({ ...draftOf(p), text: 'y' }, p)).toBe(true)
    expect(changed(NEW_DRAFT, null)).toBe(false)
    expect(changed({ ...NEW_DRAFT, name: 'a' }, null)).toBe(true)
  })
})
