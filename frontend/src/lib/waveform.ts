// Per-speaker waveforms under the player. Pure; Waveform.svelte draws them.
import type { TrimRange, TrimTarget } from './trim'

/** Peaks from `GET /api/peaks`: per channel (0 = mic, 1 = system), values 0..1. */
export type Peaks = { secs: number; channels: number[][] }

export type Row = { ch: number; who: string; label: string }

/** A channel whose loudest peak is below this is drawn against it, so its noise stays small. */
const QUIET = 0.12

/** Bar height 0..1 for peak `v` of a channel whose loudest peak is `max`; the curve lifts quiet speech. */
export const level = (v: number, max: number): number => Math.min(1, Math.max(0, v / Math.max(max, QUIET))) ** 0.6

/** `count` bars from `peaks`: each the loudest peak of its slice, as a `level`. */
export function bars(peaks: number[], count: number, max: number): number[] {
  const n = peaks.length
  return Array.from({ length: count }, (_, i) => {
    if (!n) return 0
    const from = Math.floor((i * n) / count)
    const to = Math.max(from + 1, Math.ceil(((i + 1) * n) / count))
    let m = 0
    for (let k = from; k < to && k < n; k++) m = Math.max(m, peaks[k])
    return level(m, max)
  })
}

/** The time under `x` pixels of a `width`-wide waveform of a `secs`-long recording. */
export function timeAt(x: number, width: number, secs: number): number {
  if (width <= 0) return 0
  return Math.min(Math.max(x / width, 0), 1) * secs
}

/** One row per channel the file has, labelled from the sidecar's speakers (channel order). */
export function rowsFor(speakers: string[], channels: number): Row[] {
  return speakers.slice(0, channels).map((who, ch) => ({ ch, who, label: who === 'others' ? 'Others' : 'Me' }))
}

/** The kept range to show on a row while trimming, or null when the trim leaves the row alone. */
export function trimShade(range: TrimRange | null, target: TrimTarget, who: string): TrimRange | null {
  if (!range) return null
  return target === 'both' || target === who ? range : null
}
