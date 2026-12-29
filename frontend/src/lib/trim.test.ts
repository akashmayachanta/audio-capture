import { describe, expect, it } from 'vitest'
import { MIN_KEPT_SECS, canSave, confirmText, fullRange, keptSecs, lengthLabel, setEnd, setStart, trimSummary } from './trim'

describe('trim range', () => {
  it('starts as the whole recording', () => {
    expect(fullRange(90)).toEqual({ start: 0, end: 90 })
  })

  it('clamps start and end into the recording', () => {
    expect(setStart({ start: 0, end: 90 }, -5, 90)).toEqual({ start: 0, end: 90 })
    expect(setEnd({ start: 0, end: 90 }, 200, 90)).toEqual({ start: 0, end: 90 })
  })

  it('a start past the end pushes the end out, keeping the minimum', () => {
    expect(setStart({ start: 0, end: 30 }, 40, 90)).toEqual({ start: 40, end: 40 + MIN_KEPT_SECS })
    // Near the end there is no room to push: the start is held back instead.
    expect(setStart({ start: 0, end: 90 }, 90, 90)).toEqual({ start: 90 - MIN_KEPT_SECS, end: 90 })
  })

  it('an end before the start pulls the start in, keeping the minimum', () => {
    expect(setEnd({ start: 40, end: 90 }, 20, 90)).toEqual({ start: 20 - MIN_KEPT_SECS, end: 20 })
    expect(setEnd({ start: 40, end: 90 }, 0, 90)).toEqual({ start: 0, end: MIN_KEPT_SECS })
  })

  it('kept length and the label', () => {
    expect(keptSecs({ start: 10, end: 70 })).toBe(60)
    expect(lengthLabel({ start: 0, end: 2910 }, 3734)).toBe('1:02:14 → 48:30')
  })

  it('moving one end leaves the other when there is room', () => {
    expect(setStart({ start: 0, end: 60 }, 10, 90)).toEqual({ start: 10, end: 60 })
    expect(setEnd({ start: 10, end: 90 }, 60, 90)).toEqual({ start: 10, end: 60 })
  })

  it('a recording shorter than the minimum stays whole', () => {
    expect(setStart(fullRange(0.5), 0.3, 0.5)).toEqual({ start: 0, end: 0.5 })
    expect(setEnd(fullRange(0.5), 0.2, 0.5)).toEqual({ start: 0, end: 0.5 })
    expect(canSave(fullRange(0.5), 0.5)).toBe(false)
  })

  it('an unknown length gives an empty range that cannot be saved', () => {
    expect(fullRange(-1)).toEqual({ start: 0, end: 0 })
    expect(canSave(fullRange(0), 0)).toBe(false)
  })

  it('saves only a real cut that keeps enough', () => {
    expect(canSave({ start: 0, end: 90 }, 90)).toBe(false)
    expect(canSave({ start: 0, end: 89.95 }, 90)).toBe(false) // under the player's step
    expect(canSave({ start: 0, end: 60 }, 90)).toBe(true)
    expect(canSave({ start: 5, end: 90 }, 90)).toBe(true)
    expect(canSave({ start: 5, end: 5.5 }, 90)).toBe(false)
    expect(canSave({ start: 0, end: 60 }, 0)).toBe(false)
  })
})

describe('trim one speaker', () => {
  it('the summary says whose audio goes and the length stays', () => {
    expect(trimSummary({ start: 0, end: 2910 }, 3734, 'both')).toBe('1:02:14 → 48:30')
    expect(trimSummary({ start: 10, end: 70 }, 90, 'me')).toBe('Mutes Me outside 0:10–1:10 · length stays 1:30')
    expect(trimSummary({ start: 0, end: 70 }, 90, 'others')).toBe('Mutes Others outside 0:00–1:10 · length stays 1:30')
  })

  it('asks before deleting, naming what goes', () => {
    expect(confirmText({ start: 0, end: 60 }, 'both')).toBe('Trim this recording to 0:00–1:00? The cut audio is deleted for good.')
    expect(confirmText({ start: 5, end: 60 }, 'others')).toBe(
      "Remove the Others audio outside 0:05–1:00? Their transcript lines there go too. This can't be undone.",
    )
  })
})
