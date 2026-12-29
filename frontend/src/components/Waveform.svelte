<script lang="ts" module>
  // Peaks by recording and version: switching back to a recording draws at once.
  const cache = new Map<string, Promise<import('../lib/waveform').Peaks>>()
</script>

<script lang="ts">
  // One waveform per speaker, and the player's seek bar: see where each one talks, click to
  // go there. A click on a speaker's name mutes them.
  // While trimming, the parts that will go are shaded on the rows the trim touches.
  import { local } from '../lib/api'
  import { fmtTime } from '../lib/format'
  import { heard, toggleSpeaker, type Listen } from '../lib/listen'
  import { jump, stepFor } from '../lib/playback'
  import type { TrimRange, TrimTarget } from '../lib/trim'
  import { bars, rowsFor, timeAt, trimShade, type Peaks } from '../lib/waveform'
  import Icon from './Icon.svelte'

  let {
    id,
    speakers,
    version = 0,
    time,
    duration,
    onseek,
    trim = null,
    listen = $bindable('all'),
  }: {
    id: string
    speakers: string[]
    version?: number
    time: number
    duration: number
    onseek: (t: number) => void
    trim?: { range: TrimRange; target: TrimTarget } | null
    listen?: Listen
  } = $props()

  /** Peaks asked for; drawn bars are the loudest of their slice. */
  const BUCKETS = 1500
  /** Bar width and gap in CSS pixels. */
  const BAR = 2
  const GAP = 1
  const ROW_H = 30

  let peaks = $state<Peaks | null>(null)
  let error = $state('')
  let width = $state(0)
  let hover = $state<number | null>(null)
  let dragging = false
  let canvases: HTMLCanvasElement[] = $state([])

  const key = $derived(`${id}|${version}`)
  $effect(() => {
    const k = key
    peaks = null
    error = ''
    let p = cache.get(k)
    if (!p) {
      p = local.peaks(id, BUCKETS, version)
      cache.set(k, p)
      p.catch(() => cache.delete(k))
    }
    p.then(
      (v) => {
        if (k === key) peaks = v
      },
      (e) => {
        if (k === key) error = (e as Error).message
      },
    )
  })

  // The file's own length once read; the player's until then.
  const secs = $derived(duration || peaks?.secs || 0)
  const rows = $derived(peaks ? rowsFor(speakers, peaks.channels.length) : rowsFor(speakers, speakers.length))
  const count = $derived(Math.max(1, Math.floor(width / (BAR + GAP))))
  const drawn = $derived(
    peaks ? peaks.channels.map((c) => bars(c, count, c.reduce((m, v) => Math.max(m, v), 0))) : [],
  )
  const pct = (t: number) => (secs > 0 ? Math.min(Math.max(t / secs, 0), 1) * 100 : 0)

  function color(name: string): string {
    return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || '#888'
  }

  $effect(() => {
    const played = secs > 0 ? time / secs : 0
    const dpr = window.devicePixelRatio || 1
    rows.forEach((row, i) => {
      const cv = canvases[i]
      const b = drawn[row.ch]
      if (!cv) return
      cv.width = Math.round(width * dpr)
      cv.height = Math.round(ROW_H * dpr)
      const g = cv.getContext('2d')
      if (!g) return
      g.setTransform(dpr, 0, 0, dpr, 0, 0)
      g.clearRect(0, 0, width, ROW_H)
      const c = color(row.who === 'others' ? '--others' : '--me')
      const mid = ROW_H / 2
      for (let k = 0; k < count; k++) {
        const x = k * (BAR + GAP)
        // Silence keeps a thin line so the row reads as a track.
        const h = Math.max(1, (b?.[k] ?? 0) * (ROW_H - 4))
        g.globalAlpha = (k + 0.5) / count <= played ? 1 : 0.5
        g.fillStyle = c
        g.fillRect(x, mid - h / 2, BAR, h)
      }
    })
  })

  function at(e: PointerEvent) {
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect()
    return timeAt(e.clientX - r.left, r.width, secs)
  }

  function down(e: PointerEvent) {
    if (!secs) return
    dragging = true
    try {
      ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
    } catch {
      // A synthetic event has no pointer to capture; seeking still works.
    }
    onseek(at(e))
  }

  function onkey(e: KeyboardEvent) {
    const step = stepFor(e.key)
    if (!step || !secs) return
    e.preventDefault()
    onseek(jump(time, step, secs))
  }

  function move(e: PointerEvent) {
    hover = at(e)
    if (dragging) onseek(hover)
  }
</script>

<div>
  <div class="flex gap-3">
      <div class="flex w-[88px] flex-none flex-col gap-1">
        {#each rows as row (row.ch)}
          {@const who = row.who === 'others' ? 'others' : 'me'}
          {@const color = who === 'others' ? 'text-others' : 'text-me'}
          {#if rows.length > 1}
            {@const on = heard(listen, who)}
            <button
              class={['flex h-[30px] items-center gap-2 rounded-md px-2 text-[13px] font-semibold hover:bg-panel-2', on ? color : 'text-muted']}
              aria-pressed={on}
              title={on ? `Mute ${row.label} and hide their lines` : `Unmute ${row.label}`}
              onclick={() => (listen = toggleSpeaker(listen, who))}
            >
              <Icon name={on ? 'volume' : 'mute'} size={16} />{row.label}
            </button>
          {:else}
            <span class={['flex h-[30px] items-center px-2 text-[13px] font-semibold', color]}>{row.label}</span>
          {/if}
        {/each}
      </div>
      <!-- The waveforms: click or drag to go there. -->
      <div
        class="relative flex min-w-0 flex-1 cursor-pointer touch-none flex-col gap-1 select-none"
        bind:clientWidth={width}
        role="slider"
        tabindex="0"
        aria-label="Seek"
        aria-valuemin={0}
        aria-valuemax={secs}
        aria-valuenow={time}
        aria-valuetext={fmtTime(time)}
        onkeydown={onkey}
        onpointerdown={down}
        onpointermove={move}
        onpointerup={() => (dragging = false)}
        onpointerleave={() => (hover = null)}
      >
        {#each rows as row, i (row.ch)}
          {@const shade = trim ? trimShade(trim.range, trim.target, row.who) : null}
          <div class={['relative h-[30px]', rows.length > 1 && !heard(listen, row.who === 'others' ? 'others' : 'me') && 'opacity-30']}>
            <canvas bind:this={canvases[i]} class="absolute inset-0 h-full w-full" class:opacity-0={!peaks && !error}></canvas>
            {#if !peaks && !error}
              <div class="absolute inset-x-0 top-1/2 h-px animate-pulse bg-line-strong"></div>
            {/if}
            {#if shade}
              <!-- What goes: dimmed and struck through; the kept range is edged in red. -->
              <div class="pointer-events-none absolute inset-y-0 left-0 bg-bg/85" style={`width:${pct(shade.start)}%`}>
                <div class="absolute inset-x-0 top-1/2 h-px bg-danger/60"></div>
              </div>
              <div class="pointer-events-none absolute inset-y-0 right-0 bg-bg/85" style={`width:${100 - pct(shade.end)}%`}>
                <div class="absolute inset-x-0 top-1/2 h-px bg-danger/60"></div>
              </div>
              <div class="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-px bg-danger" style={`left:${pct(shade.start)}%`}></div>
              <div class="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-px bg-danger" style={`left:${pct(shade.end)}%`}></div>
            {/if}
          </div>
        {/each}
        {#if secs}
          <div class="pointer-events-none absolute inset-y-0 w-0.5 -translate-x-px rounded bg-accent" style={`left:${pct(time)}%`}></div>
        {/if}
        {#if hover !== null}
          <div class="pointer-events-none absolute inset-y-0 w-px bg-fg/40" style={`left:${pct(hover)}%`}></div>
          <div
            class="pointer-events-none absolute -top-6 z-10 -translate-x-1/2 rounded-md bg-raised px-1.5 py-0.5 text-[11.5px] tabular-nums shadow-card"
            style={`left:${pct(hover)}%`}
          >
            {fmtTime(hover)}
          </div>
        {/if}
      </div>
  </div>
  {#if error}<div class="mt-1 pl-[100px] text-[12.5px] text-muted">No waveform: {error}</div>{/if}
</div>
