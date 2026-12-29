<script lang="ts">
  import { local } from '../lib/api'
  import { fmtTime } from '../lib/format'
  import type { Listen } from '../lib/listen'
  import { parseTranscript, transcriptMeta, visibleSegments, type Transcript } from '../lib/transcript'
  import Icon from './Icon.svelte'

  let {
    id,
    transcribed,
    version = null,
    time,
    playing,
    speakers,
    listen,
    onseek,
  }: {
    id: string
    transcribed: boolean
    version?: number | null
    time: number
    playing: boolean
    speakers: string[]
    /** A muted speaker's lines are hidden. */
    listen: Listen
    onseek: (t: number) => void
  } = $props()

  let transcript = $state<Transcript | null>(null)
  let loadError = $state('')
  let rows: HTMLElement[] = $state([])

  // The parent rebuilds the recording object on every poll, which reruns an
  // effect reading the props directly; a derived only fires when its value changes.
  const recId = $derived(id)
  const fileVersion = $derived(version)
  const has = $derived(transcribed)
  let shownFor = ''

  // Reloads when the recording changes or its transcript file is rewritten (Redo).
  $effect(() => {
    const want = recId
    void fileVersion
    loadError = ''
    // A redone transcript replaces the old one in place, without a blank in between.
    if (!has || want !== shownFor) transcript = null
    shownFor = want
    if (!has) return
    local
      .transcript(want)
      .then((md) => {
        if (want === id) transcript = md == null ? null : parseTranscript(md)
      })
      .catch((e) => {
        if (want === id) loadError = e.message
      })
  })

  const segments = $derived(visibleSegments(transcript?.segments ?? [], speakers, listen))

  // The line being played: the last one that started before now.
  const current = $derived.by(() => {
    if (!playing && time <= 0) return -1
    let idx = -1
    for (let i = 0; i < segments.length; i++) {
      if (segments[i].start <= time + 0.25) idx = i
      else break
    }
    return idx
  })

  $effect(() => {
    if (current >= 0 && playing) rows[current]?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  })

  const meta = $derived(transcript ? transcriptMeta(transcript) : '')
</script>

{#if loadError}
  <div class="hint mt-5"><Icon name="alert" size={16} /> Could not read the transcript: {loadError}</div>
{:else if !transcript}
  <div class="py-6 text-muted">Loading transcript…</div>
{:else}
  {#if segments.length === 0}
    <div class="py-10 text-muted">{transcript.segments.length ? `No lines from ${listen === 'me' ? 'Me' : 'Others'}.` : 'No speech detected.'}</div>
  {:else}
    <ol class="-mx-3.5 mt-4 mb-0 list-none p-0">
      {#each segments as s, i (i + ':' + s.start + s.speaker)}
        <li bind:this={rows[i]} class={['grid grid-cols-[72px_minmax(0,1fr)] gap-x-4 rounded-[10px] px-3.5 py-2', i === current && 'bg-sel']}>
          <div>
            <div class={['truncate text-[13px] leading-6 font-semibold', s.speaker === 'me' ? 'text-me' : 'text-others']} title={s.name}>{s.name}</div>
            <button class="block text-[12.5px] text-muted tabular-nums hover:text-accent hover:underline" title="Play from here" onclick={() => onseek(s.start)}
              >{fmtTime(s.start)}</button
            >
          </div>
          <div class="text-[15px] leading-6">{s.text}</div>
        </li>
      {/each}
    </ol>
  {/if}
  {#if meta}<p class="mt-6 text-[12.5px] text-muted">{meta}</p>{/if}
{/if}
