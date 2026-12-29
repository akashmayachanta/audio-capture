import { afterEach, describe, expect, it, vi } from 'vitest'
import { ApiError, audioUrl, local } from './api'

afterEach(() => vi.unstubAllGlobals())

const reply = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

describe('audioUrl', () => {
  it('has no version by default', () => {
    expect(audioUrl('a b')).toBe('/api/audio?id=a%20b')
  })

  it('adds the version after a trim so the player reloads', () => {
    expect(audioUrl('x', 1734)).toBe('/api/audio?id=x&v=1734')
  })
})

describe('local.trim', () => {
  it('posts the id and range and returns the new length', async () => {
    const fetch = vi.fn().mockResolvedValue(reply(200, { duration_secs: 2 }))
    vi.stubGlobal('fetch', fetch)
    await expect(local.trim('rec', 0.5, 2.5)).resolves.toEqual({ duration_secs: 2 })
    const [url, init] = fetch.mock.calls[0]
    expect(url).toBe('/api/trim')
    expect(init.method).toBe('POST')
    expect(JSON.parse(init.body)).toEqual({ id: 'rec', start: 0.5, end: 2.5 })
  })

  it('throws the server error for a bad range', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(reply(400, { error: 'a trim must keep at least 1 s' })))
    const err = await local.trim('rec', 2, 1).catch((e) => e)
    expect(err).toBeInstanceOf(ApiError)
    expect(err.status).toBe(400)
    expect(err.message).toBe('a trim must keep at least 1 s')
  })
})

describe('local.trim for one speaker', () => {
  it('sends the speaker', async () => {
    const fetch = vi.fn().mockResolvedValue(reply(200, { duration_secs: 90 }))
    vi.stubGlobal('fetch', fetch)
    await local.trim('rec', 1, 2, 'others')
    expect(JSON.parse(fetch.mock.calls[0][1].body)).toEqual({ id: 'rec', start: 1, end: 2, speaker: 'others' })
  })
})

describe('local.summarize', () => {
  it('posts the details and returns the Markdown', async () => {
    const fetch = vi.fn().mockResolvedValue(reply(200, { markdown: 'Hi' }))
    vi.stubGlobal('fetch', fetch)
    const details = { subject: 'S', attendees: 'A, B', absent: '' }
    await expect(local.summarize('rec', 'email', details)).resolves.toBe('Hi')
    expect(fetch.mock.calls[0][0]).toBe('/api/summary')
    expect(JSON.parse(fetch.mock.calls[0][1].body)).toEqual({ id: 'rec', prompt: 'email', ...details })
  })
  it('has no summary yet on a 404', async () => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(reply(404, { error: 'no summary yet' })))
    await expect(local.summary('rec', 'email')).resolves.toBeNull()
  })
})

describe('local.peaks', () => {
  it('asks for n buckets of the version shown', async () => {
    const fetch = vi.fn().mockResolvedValue(reply(200, { secs: 3, channels: [[0], [0]] }))
    vi.stubGlobal('fetch', fetch)
    await expect(local.peaks('a b', 800, 17)).resolves.toEqual({ secs: 3, channels: [[0], [0]] })
    expect(fetch.mock.calls[0][0]).toBe('/api/peaks?id=a%20b&n=800&v=17')
  })
})
