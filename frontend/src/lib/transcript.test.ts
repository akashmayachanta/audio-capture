import { describe, expect, it } from 'vitest'
import { parseTranscript, transcriptMeta, visibleSegments } from './transcript'

// Same layout as backend/transcriber/app/markdown.py `to_markdown`.
const SAMPLE = [
  '# Transcript: 2026-11-13 11:15 · Chrome',
  '',
  '- **Recording:** `2026-11-13_1115_Chrome.opus`',
  '- **Date:** 2026-11-13 11:15',
  '- **Apps:** Chrome',
  '- **Duration:** 1:02:05',
  '- **Transcribed with:** Cactus Whistle on CPU, 6.1x real time',
  '',
  '---',
  '',
  '**[00:00:12] Me:** Hello, can you hear me?',
  '',
  'a line I added by hand',
  '',
  '**[01:02:03] Others:** Yes, loud and clear.',
  '',
].join('\n')

describe('parseTranscript', () => {
  it('reads the title, fields and lines', () => {
    const t = parseTranscript(SAMPLE)
    expect(t.title).toBe('2026-11-13 11:15 · Chrome')
    expect(t.fields['Recording']).toBe('2026-11-13_1115_Chrome.opus')
    expect(t.fields['Duration']).toBe('1:02:05')
    expect(t.segments).toEqual([
      { speaker: 'me', name: 'Me', start: 12, text: 'Hello, can you hear me?' },
      { speaker: 'others', name: 'Others', start: 3723, text: 'Yes, loud and clear.' },
    ])
  })

  it('has no lines when no speech was detected', () => {
    expect(parseTranscript('# Transcript: x\n\n---\n\n_No speech detected._\n').segments).toEqual([])
  })

  it('reads hours beyond 9', () => {
    expect(parseTranscript('**[12:00:00] Me:** x').segments[0].start).toBe(43200)
  })

  it('never throws on empty input', () => {
    expect(parseTranscript('')).toEqual({ title: '', fields: {}, segments: [] })
  })

  it('accepts CRLF line endings', () => {
    expect(parseTranscript('# Transcript: a\r\n**[00:00:01] Others:** hi\r\n').segments).toEqual([
      { speaker: 'others', name: 'Others', start: 1, text: 'hi' },
    ])
  })

  it('reads any speaker label (a one-channel file from Whisper Max is "Speaker"), with colons in the text', () => {
    const t = parseTranscript('- **Speakers:** Speaker\n**[00:00:04] Speaker:** Yes: the numbers first.')
    expect(t.fields['Speakers']).toBe('Speaker')
    expect(t.segments).toEqual([{ speaker: 'others', name: 'Speaker', start: 4, text: 'Yes: the numbers first.' }])
  })
})

describe('transcriptMeta', () => {
  it('shows duration, how long it took, then the engine', () => {
    const t = parseTranscript(SAMPLE + '\n- **Transcription time:** 2:15')
    expect(transcriptMeta(t)).toBe('Duration 1:02:05 · Took 2:15 · Cactus Whistle on CPU, 6.1x real time')
  })

  it('leaves out what an older transcript does not have', () => {
    expect(transcriptMeta(parseTranscript(SAMPLE))).toBe('Duration 1:02:05 · Cactus Whistle on CPU, 6.1x real time')
    expect(transcriptMeta(parseTranscript(''))).toBe('')
  })
})

describe('visibleSegments', () => {
  const { segments } = parseTranscript(SAMPLE)
  it('hides the lines of a muted speaker', () => {
    expect(visibleSegments(segments, ['me', 'others'], 'all')).toHaveLength(2)
    expect(visibleSegments(segments, ['me', 'others'], 'others').map((s) => s.name)).toEqual(['Others'])
  })
  it('shows every line of a one-channel file, whose label may not match its channel', () => {
    const one = parseTranscript('**[00:00:04] Speaker:** hi').segments
    expect(visibleSegments(one, ['me'], 'me')).toEqual(one)
  })
})
