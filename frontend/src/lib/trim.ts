// Trim bar state: which part of a recording to keep. Pure; TrimBar.svelte shows it.
import { fmtTime } from './format'

export type TrimRange = { start: number; end: number }

/** The shortest recording a trim may leave (the server checks the same). */
export const MIN_KEPT_SECS = 1
/** Cuts smaller than the player's seek step don't count as a change. */
const SLACK = 0.1

const clamp = (t: number, total: number) => Math.min(Math.max(t, 0), Math.max(total, 0))

export const fullRange = (total: number): TrimRange => ({ start: 0, end: Math.max(total, 0) })

/** Moves the start to `t`; an end too close is pushed out, and near the file's end the start is held back. */
export function setStart(r: TrimRange, t: number, total: number): TrimRange {
  if (total < MIN_KEPT_SECS) return fullRange(total)
  const start = Math.min(clamp(t, total), Math.max(total - MIN_KEPT_SECS, 0))
  return { start, end: Math.max(r.end, start + MIN_KEPT_SECS) }
}

/** Moves the end to `t`; a start too close is pulled in, and near the file's start the end is held back. */
export function setEnd(r: TrimRange, t: number, total: number): TrimRange {
  if (total < MIN_KEPT_SECS) return fullRange(total)
  const end = Math.max(clamp(t, total), Math.min(MIN_KEPT_SECS, total))
  return { start: Math.min(r.start, end - MIN_KEPT_SECS), end }
}

export const keptSecs = (r: TrimRange): number => r.end - r.start

/** "1:02:14 → 48:30" */
export const lengthLabel = (r: TrimRange, total: number): string => `${fmtTime(total)} → ${fmtTime(keptSecs(r))}`

export const canSave = (r: TrimRange, total: number): boolean =>
  total > 0 && keptSecs(r) >= MIN_KEPT_SECS && (r.start > SLACK || r.end < total - SLACK)

/** What a trim cuts: the whole recording, or one speaker's audio (the length stays). */
export type TrimTarget = 'both' | 'me' | 'others'

const whoLabel = (t: TrimTarget) => (t === 'others' ? 'Others' : 'Me')

/** The line beside the Start/End buttons. */
export const trimSummary = (r: TrimRange, total: number, target: TrimTarget): string =>
  target === 'both'
    ? lengthLabel(r, total)
    : `Mutes ${whoLabel(target)} outside ${fmtTime(r.start)}–${fmtTime(r.end)} · length stays ${fmtTime(total)}`

/** The question before saving. */
export const confirmText = (r: TrimRange, target: TrimTarget): string =>
  target === 'both'
    ? `Trim this recording to ${fmtTime(r.start)}–${fmtTime(r.end)}? The cut audio is deleted for good.`
    : `Remove the ${whoLabel(target)} audio outside ${fmtTime(r.start)}–${fmtTime(r.end)}? Their transcript lines there go too. This can't be undone.`
