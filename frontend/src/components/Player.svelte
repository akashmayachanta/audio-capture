<script lang="ts">
  // Plays a recording as-is (Ogg Opus: one channel per speaker). Web Audio routes
  // each channel to both ears, so you don't hear yourself in one ear only, and
  // `listen` mutes a speaker. The waveform above it is the seek bar.
  import type { Snippet } from 'svelte'
  import { audioUrl } from '../lib/api'
  import { fmtTime } from '../lib/format'
  import { listenGains, type Listen } from '../lib/listen'
  import { jump, SPEEDS } from '../lib/playback'
  import Icon from './Icon.svelte'

  let {
    id,
    speakers,
    time = $bindable(0),
    playing = $bindable(false),
    version = 0,
    duration = $bindable(0),
    listen,
    trimming = false,
    children,
  }: {
    id: string
    speakers: string[]
    time?: number
    playing?: boolean
    version?: number
    duration?: number
    listen: Listen
    /** Speed and volume make room for the trim controls. */
    trimming?: boolean
    children: Snippet
  } = $props()

  let audio: HTMLAudioElement
  let paused = $state(true)
  let volume = $state(1)
  let speed = $state(1)
  let error = $state('')

  let ctx: AudioContext | null = null
  let gains: GainNode[] = []

  // Release the audio device when the player goes away.
  $effect(() => () => {
    void ctx?.close()
    ctx = null
  })

  $effect(() => {
    playing = !paused
  })

  // A new recording. Duration and position reset through the element's own
  // events when `src` changes; setting them here would race those events.
  // Through a derived: the parent rebuilds the recording object on every poll,
  // and reading `id` directly would clear the error each time.
  const recId = $derived(id)
  $effect(() => {
    void recId
    error = ''
  })

  // The default too: a new `src` goes back to it.
  $effect(() => {
    audio.defaultPlaybackRate = speed
    audio.playbackRate = speed
  })

  $effect(() => {
    const [a, b] = listenGains(speakers, listen)
    if (gains.length) {
      gains[0].gain.value = a
      gains[1].gain.value = b
    }
  })

  function ensureGraph() {
    if (ctx) return
    ctx = new AudioContext()
    const src = ctx.createMediaElementSource(audio)
    const split = ctx.createChannelSplitter(2)
    const merge = ctx.createChannelMerger(2)
    src.connect(split)
    gains = [ctx.createGain(), ctx.createGain()]
    gains.forEach((g, ch) => {
      split.connect(g, ch)
      g.connect(merge, 0, 0)
      g.connect(merge, 0, 1)
    })
    merge.connect(ctx.destination)
    const [a, b] = listenGains(speakers, listen)
    gains[0].gain.value = a
    gains[1].gain.value = b
  }

  export async function play() {
    ensureGraph()
    await ctx?.resume()
    try {
      await audio.play()
    } catch (e) {
      if ((e as Error).name !== 'AbortError') error = (e as Error).message
    }
  }

  export function seek(t: number, andPlay = true) {
    audio.currentTime = Math.max(0, t)
    time = audio.currentTime
    if (andPlay) void play()
  }

  export function pause() {
    audio.pause()
  }

  function toggle() {
    if (paused) void play()
    else audio.pause()
  }

  function onError() {
    error = `This recording cannot be played here (${audio.error?.message || 'decode error'}).`
  }

  const skip = (by: number) => seek(jump(time, by, duration), !paused)
</script>

<div class="mt-2 flex min-h-11 flex-wrap items-center gap-x-1.5 gap-y-2">
  <audio
    bind:this={audio}
    src={audioUrl(id, version)}
    preload="metadata"
    bind:paused
    bind:currentTime={time}
    bind:duration
    bind:volume
    onerror={onError}
  ></audio>

  <button
    class="mr-1.5 grid size-10 flex-none place-items-center rounded-full bg-accent text-on-accent hover:enabled:brightness-110 disabled:opacity-40"
    onclick={toggle}
    aria-label={paused ? 'Play' : 'Pause'}
    disabled={!!error}
  >
    <Icon name={paused ? 'play' : 'pause'} size={paused ? 18 : 20} filled={paused} />
  </button>

  <button class="quiet-btn" title="Back 10 seconds" aria-label="Back 10 seconds" disabled={!duration} onclick={() => skip(-10)}>−10 s</button>
  <button class="quiet-btn" title="Forward 10 seconds" aria-label="Forward 10 seconds" disabled={!duration} onclick={() => skip(10)}>+10 s</button>
  <span class="ml-2 text-[13px] whitespace-nowrap tabular-nums">{fmtTime(time)} <span class="text-muted">/ {fmtTime(duration)}</span></span>
  <span class="flex-1"></span>

  {#if !trimming}
    <select class="h-[34px] rounded-md bg-panel px-1.5 text-[13px] hover:bg-panel-2" aria-label="Playback speed" bind:value={speed}>
      {#each SPEEDS as s (s)}<option value={s}>{s}× speed</option>{/each}
    </select>
    <div class="mr-3 hidden items-center gap-0.5 lg:flex">
    <button class="icon-btn" aria-label={volume === 0 ? 'Unmute' : 'Mute'} onclick={() => (volume = volume === 0 ? 1 : 0)}>
      <Icon name={volume === 0 ? 'mute' : 'volume'} />
    </button>
    <input class="range w-20 flex-none" type="range" min="0" max="1" step="0.05" bind:value={volume} style={`--pct:${volume * 100}%`} aria-label="Volume" />
    </div>
  {/if}
  {@render children()}

  {#if error}
    <div class="flex w-full items-center gap-1.5 text-[12.5px] text-danger"><Icon name="alert" size={15} /> {error}</div>
  {/if}
</div>
