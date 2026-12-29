import { describe, expect, it } from 'vitest'
import { jump, SPEEDS, stepFor } from './playback'

describe('jump', () => {
  it('stays inside the recording', () => {
    expect(jump(5, -10, 60)).toBe(0)
    expect(jump(55, 10, 60)).toBe(60)
    expect(jump(20, 10, 60)).toBe(30)
  })
  it('works before the length is known', () => {
    expect(jump(20, 10, 0)).toBe(30)
    expect(jump(20, 10, NaN)).toBe(30)
  })
})

describe('stepFor', () => {
  it('maps the keys of a slider to seconds', () => {
    expect([stepFor('ArrowLeft'), stepFor('ArrowRight'), stepFor('PageUp'), stepFor('a')]).toEqual([-5, 5, 30, 0])
  })
})

it('offers normal speed', () => expect(SPEEDS).toContain(1))
