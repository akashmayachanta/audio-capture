// Reads the transcript Markdown AudCap writes next to a recording
// (format: `to_markdown_with` in backend/recorder/src/speech_api.rs). Lines that are not transcript
// lines are ignored, so hand edits survive.

import { heard, type Listen } from './listen'

export type Speaker = 'me' | 'others'
/** `speaker`: which side (the mic is "me", everyone else "others"); `name`: the label as written in the
 * transcript ("Me", "Others", or e.g. "Speaker" for a one-channel file sent to a Whisper Max server). */
export type Segment = { speaker: Speaker; name: string; start: number; text: string }
export type Transcript = { title: string; fields: Record<string, string>; segments: Segment[] }

const LINE = /^\*\*\[(\d+):(\d\d):(\d\d)\] ([^*:\n]+?):\*\* ?(.*)$/
const FIELD = /^- \*\*(.+?):\*\* (.*)$/

/** The line under a transcript: "Duration 1:05 · Took 0:42 · <engine>", parts the file lacks left out. */
export function transcriptMeta(t: Transcript): string {
  const f = t.fields
  return [f['Duration'] && `Duration ${f['Duration']}`, f['Transcription time'] && `Took ${f['Transcription time']}`, f['Transcribed with']]
    .filter(Boolean)
    .join(' · ')
}

export function parseTranscript(md: string): Transcript {
  const t: Transcript = { title: '', fields: {}, segments: [] }
  for (const raw of md.split('\n')) {
    const line = raw.replace(/\r$/, '')
    let m: RegExpMatchArray | null
    if (line.startsWith('# ') && !t.title) {
      t.title = line.slice(2).replace(/^Transcript: /, '').trim()
    } else if ((m = line.match(FIELD))) {
      t.fields[m[1]] = m[2].replace(/^`+|`+$/g, '')
    } else if ((m = line.match(LINE))) {
      const [, h, mi, s, who, said] = m
      t.segments.push({
        speaker: who === 'Me' ? 'me' : 'others',
        name: who,
        start: Number(h) * 3600 + Number(mi) * 60 + Number(s),
        text: said,
      })
    }
  }
  return t
}

/** The lines of the speakers being heard. A one-channel file has nobody to mute: all of them. */
export const visibleSegments = (segments: Segment[], speakers: string[], listen: Listen): Segment[] =>
  speakers.length > 1 ? segments.filter((s) => heard(listen, s.speaker)) : segments
