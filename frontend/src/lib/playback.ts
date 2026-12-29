// Player controls that need no audio element.

export const SPEEDS = [0.75, 1, 1.25, 1.5, 1.75, 2]

/** `by` seconds from `time`, inside the recording (`duration` is 0 or NaN until it is known). */
export function jump(time: number, by: number, duration: number): number {
  const to = Math.max(0, time + by)
  return duration > 0 ? Math.min(to, duration) : to
}

const STEPS: Record<string, number> = { ArrowLeft: -5, ArrowDown: -5, ArrowRight: 5, ArrowUp: 5, PageDown: -30, PageUp: 30 }

/** Seconds a key moves the waveform's playhead; 0 = not a slider key. */
export const stepFor = (key: string): number => STEPS[key] ?? 0
