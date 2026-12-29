import { describe, expect, it } from 'vitest'
import { bars, level, rowsFor, timeAt, trimShade } from './waveform'

describe('waveform', () => {
  it('bars take the loudest peak of each slice', () => {
    expect(bars([0.1, 0.5, 0.2, 0.0, 0.3, 0.1], 3, 1)).toEqual([0.5, 0.2, 0.3].map((v) => level(v, 1)))
  })

  it('bars are scaled to the channel loudest, with a curve that lifts quiet speech', () => {
    const b = bars([0.2, 0.05, 0], 3, 0.2)
    expect(b[0]).toBe(1)
    expect(b[1]).toBeGreaterThan(0.25) // 0.05 / 0.2 = 0.25 before the curve
    expect(b[2]).toBe(0)
  })

  it('a near-silent channel stays flat instead of blowing up its noise', () => {
    expect(Math.max(...bars([0.001, 0.002], 2, 0.002))).toBeLessThan(0.1)
  })

  it('more bars than peaks repeats peaks; no bars or peaks gives none', () => {
    expect(bars([0.4, 0.8], 4, 0.8).length).toBe(4)
    expect(bars([], 5, 1)).toEqual([0, 0, 0, 0, 0])
    expect(bars([1], 0, 1)).toEqual([])
  })

  it('maps a click to a time inside the recording', () => {
    expect(timeAt(50, 200, 80)).toBe(20)
    expect(timeAt(-5, 200, 80)).toBe(0)
    expect(timeAt(400, 200, 80)).toBe(80)
    expect(timeAt(10, 0, 80)).toBe(0)
  })

  it('one row per speaker in channel order', () => {
    expect(rowsFor(['me', 'others'], 2)).toEqual([
      { ch: 0, who: 'me', label: 'Me' },
      { ch: 1, who: 'others', label: 'Others' },
    ])
    expect(rowsFor(['others'], 1)).toEqual([{ ch: 0, who: 'others', label: 'Others' }])
    // The file has fewer channels than the sidecar says.
    expect(rowsFor(['me', 'others'], 1)).toEqual([{ ch: 0, who: 'me', label: 'Me' }])
  })

  it('shades the cut parts of the rows the trim touches', () => {
    const r = { start: 10, end: 50 }
    expect(trimShade(r, 'both', 'me')).toEqual(r)
    expect(trimShade(r, 'me', 'me')).toEqual(r)
    expect(trimShade(r, 'me', 'others')).toBeNull()
    expect(trimShade(null, 'both', 'me')).toBeNull()
  })
})
