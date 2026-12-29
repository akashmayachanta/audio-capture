<script lang="ts">
  import { onMount } from 'svelte'
  import Icon from '../components/Icon.svelte'
  import Player from '../components/Player.svelte'
  import RecordingList from '../components/RecordingList.svelte'
  import Segmented from '../components/Segmented.svelte'
  import ServiceButton from '../components/ServiceButton.svelte'
  import SummaryView from '../components/SummaryView.svelte'
  import TranscriptView from '../components/TranscriptView.svelte'
  import TrimBar from '../components/TrimBar.svelte'
  import Waveform from '../components/Waveform.svelte'
  import type { TrimRange, TrimTarget } from '../lib/trim'
  import { local, transcriber } from '../lib/api'
  import { recordingsRoute, summaryProblem } from '../lib/connections'
  import { fmtDuration } from '../lib/format'
  import { mergeRecordings, sameFolder, type Job, type LocalRecording } from '../lib/recordings'
  import type { createTranscriber } from '../lib/transcriber.svelte'

  let { tx, active = true }: { tx: ReturnType<typeof createTranscriber>; active?: boolean } = $props()

  let recordings = $state<LocalRecording[]>([])
  let outputDir = $state('')
  let loaded = $state(false)
  let loadError = $state('')
  let actionError = $state('')
  let selected = $state<string | null>(null)
  let time = $state(0)
  let playing = $state(false)
  let player: Player | undefined = $state()
  let audioSecs = $state(0)
  // Trim bar: open for one recording; `versions` reloads a trimmed file in the player.
  let trimFor = $state<string | null>(null)
  let trimBusy = $state(false)
  // The open bar's choice, shaded on the waveforms.
  let trimRange = $state<TrimRange | undefined>()
  let trimTarget = $state<TrimTarget>('both')
  let versions = $state<Record<string, number>>({})

  // Speech-server jobs run in the tray. Which service Transcribe uses is set in
  // Settings → Transcription and read from the config here (not from the tray, whose
  // web server may be off); `uses` is null until the config is read.
  let apiJobs = $state<Job[]>([])
  let apiError = $state('')
  let apiProblem = $state('')
  let uses = $state<'local' | 'api' | null>(null)
  let apiActive = new Set<number>()
  let view = $state<'transcript' | 'summary'>('transcript')
  let noSummary = $state('')

  async function pollSpeech() {
    try {
      const r = await local.speechJobs()
      apiJobs = r.jobs
      apiError = ''
    } catch (e) {
      apiError = (e as Error).message
    }
    const now = new Set(apiJobs.filter((j) => j.state === 'queued' || j.state === 'running').map((j) => j.id))
    const finished = [...apiActive].some((id) => !now.has(id))
    apiActive = now
    if (finished) void refresh()
  }

  async function readService() {
    try {
      const { config } = await local.getConfig()
      ;({ uses, problem: apiProblem } = recordingsRoute(config))
      noSummary = summaryProblem(config)
    } catch (e) {
      loadError = (e as Error).message
    }
  }

  async function refresh() {
    void readService()
    try {
      const r = await local.recordings()
      recordings = r.recordings
      outputDir = r.output_dir
      loadError = ''
      if (!selected || !recordings.some((x) => x.id === selected)) selected = recordings[0]?.id ?? null
    } catch (e) {
      loadError = (e as Error).message
    }
    loaded = true
  }

  onMount(() => {
    void refresh()
    void pollSpeech()
    let speechTimer: ReturnType<typeof setTimeout>
    const loopSpeech = async () => {
      if (active && document.visibilityState === 'visible') await pollSpeech()
      speechTimer = setTimeout(loopSpeech, apiActive.size ? 2000 : 5000)
    }
    speechTimer = setTimeout(loopSpeech, 2000)
    const onFocus = () => void refresh()
    window.addEventListener('focus', onFocus)
    // A recording made while the window stays in front (hotkey, auto-record) shows up by itself.
    const timer = setInterval(() => {
      if (active && document.visibilityState === 'visible') void refresh()
    }, 5000)
    return () => {
      window.removeEventListener('focus', onFocus)
      clearInterval(timer)
      clearTimeout(speechTimer)
    }
  })

  // Back from Settings: the recordings folder or the speech API may have changed.
  let wasActive = true // onMount does the first load
  $effect(() => {
    if (active && !wasActive) {
      void refresh()
      void pollSpeech()
    }
    wasActive = active
  })

  // A transcription finished: its .md is on disk now.
  $effect(() => {
    if (tx.current.finishedJobIds.length) void refresh()
  })

  const t = $derived(tx.current)
  const rows = $derived(mergeRecordings(recordings, [...(t.online ? (t.state?.jobs ?? []) : []), ...apiJobs]))
  const rec = $derived(rows.find((r) => r.id === selected) ?? null)
  const busy = $derived(rec?.job?.state === 'queued' || rec?.job?.state === 'running')
  const folderMismatch = $derived(!!(t.online && t.state && outputDir && !sameFolder(t.state.recordings_dir, outputDir)))
  const modelReady = $derived(!!t.state?.engine.active)
  const apiReady = $derived(!apiProblem)
  const canTranscribe = $derived(uses === 'api' ? apiReady : uses === 'local' && t.online && modelReady && !folderMismatch)

  function transcribe(id: string) {
    return act(async () => {
      if (uses === 'api') {
        await local.speechTranscribe(id)
        await pollSpeech()
      } else await transcriber.transcribe(id)
    })
  }

  function cancel(job: Job) {
    return act(async () => {
      if (job.source === 'api') {
        await local.speechCancel(job.id)
        await pollSpeech()
      } else await transcriber.cancel(job.id)
    })
  }

  async function act(f: () => Promise<unknown>) {
    actionError = ''
    try {
      await f()
      await tx.poll()
    } catch (e) {
      actionError = (e as Error).message
    }
  }

  function openTrim(id: string) {
    trimRange = undefined
    trimTarget = 'both'
    trimFor = id
  }

  async function saveTrim(id: string, r: TrimRange, target: TrimTarget) {
    trimBusy = true
    player?.pause()
    await act(async () => {
      await local.trim(id, r.start, r.end, target === 'both' ? undefined : target)
      versions[id] = Date.now()
      trimFor = null
      await refresh()
    })
    trimBusy = false
  }

  function deleteTranscript(id: string) {
    if (!confirm('Delete this transcript? The recording is kept, and you can transcribe it again.')) return
    void act(async () => {
      await local.deleteTranscript(id)
      await refresh()
    })
  }

  function deleteRecording(id: string) {
    const r = rows.find((x) => x.id === id)
    const what = r ? [r.started || r.file, r.apps.join(', ')].filter(Boolean).join(' · ') : id
    const extra = r?.transcribed ? ' with its transcript and summary' : ''
    if (!confirm(`Delete the recording ${what}${extra}? This cannot be undone.`)) return
    void act(async () => {
      try {
        await local.deleteRecording(id)
      } finally {
        await refresh()
      }
    })
  }

  const title =(r: NonNullable<typeof rec>) => [r.started || r.file, r.apps.join(', ')].filter(Boolean).join(' · ')
</script>

<div class="grid h-full min-h-0 grid-cols-[280px_1fr] lg:grid-cols-[minmax(300px,360px)_1fr]">
  <aside class="flex min-h-0 flex-col border-r border-line bg-panel">
    <header class="flex items-center justify-between pt-3.5 pr-2.5 pb-1.5 pl-[18px]">
      <h2 class="m-0 text-[15px] font-semibold">Recordings <span class="ml-1 font-medium text-faint">{recordings.length || ''}</span></h2>
      <div class="flex gap-0.5">
        <button class="icon-btn" title="Refresh" aria-label="Refresh" onclick={refresh}><Icon name="refresh" /></button>
        <button class="icon-btn" title="Open recordings folder" aria-label="Open recordings folder" onclick={() => act(() => local.openFolder())}>
          <Icon name="folder" />
        </button>
      </div>
    </header>

    <div class="flex flex-col gap-1.5 px-3 [&:not(:empty)]:pb-1.5">
      {#if uses === null}
        <!-- Waiting for the tray: no hints until it answers. -->
        {#if apiError}
          <div class="hint"><Icon name="alert" size={16} /> {apiError}</div>
        {/if}
      {:else if uses === 'api'}
        {#if apiError}
          <div class="hint"><Icon name="alert" size={16} /> {apiError}</div>
        {:else if !apiReady}
          <div class="hint">
            <Icon name="alert" size={16} />
            <span
              ><a href="#/settings/transcription">Set up the service in Settings → Transcription.</a>{#if apiProblem}<br />{apiProblem}{/if}</span
            >
          </div>
        {/if}
      {:else if !t.online}
        <div class="hint hint-neutral items-center">
          <span class="flex-1">{tx.service.phase === 'starting' ? 'Starting the transcriber…' : 'Transcription is offline.'}</span>
          <ServiceButton {tx} small />
        </div>
        {#if tx.service.failure}
          <div class="hint"><Icon name="alert" size={16} /> <span class="whitespace-pre-wrap">{tx.service.failure}</span></div>
        {/if}
      {:else if folderMismatch}
        <div class="hint">
          <Icon name="alert" size={16} />
          <span
            >The transcriber reads <code class="font-mono text-[11.5px] break-all">{t.state?.recordings_dir}</code> but AudCap saves to
            <code class="font-mono text-[11.5px] break-all">{outputDir}</code>. Point both at the same folder to transcribe.</span
          >
        </div>
      {:else if !modelReady}
        <div class="hint hint-neutral">Load a transcription model in Settings to transcribe.</div>
      {/if}
      {#if actionError}
        <div class="hint"><Icon name="alert" size={16} /> {actionError}</div>
      {/if}
    </div>

    <div class="flex-1 overflow-y-auto pb-3">
      {#if loadError}
        <div class="px-6 py-12 text-center text-muted">Could not list recordings: {loadError}</div>
      {:else if loaded && rows.length === 0}
        <div class="px-6 py-12 text-center text-muted">No recordings yet in<br /><code class="font-mono text-[11.5px] break-all">{outputDir}</code></div>
      {:else}
        <RecordingList
          {rows}
          {selected}
          {canTranscribe}
          onselect={(id) => (selected = id)}
          ontranscribe={transcribe}
          oncancel={cancel}
          ondelete={deleteRecording}
        />
      {/if}
    </div>
  </aside>

  <section class="min-w-0 overflow-y-auto px-5 pt-[18px] pb-10 lg:px-8 lg:pt-[22px] lg:pb-12">
    {#if rec}
      <h1 class="m-0 text-[21px] font-semibold tracking-tight">{title(rec)}</h1>
      <div class="mt-2.5 mb-4 flex flex-wrap gap-1.5 text-xs">
        {#if rec.duration_secs != null}<span class="rounded-full border border-line bg-panel px-2.5 py-0.5 text-muted">{fmtDuration(rec.duration_secs)}</span>{/if}
        {#if rec.trigger}<span class="rounded-full border border-line bg-panel px-2.5 py-0.5 text-muted">{rec.trigger === 'auto' ? 'Auto-recorded' : 'Manual'}</span>{/if}
        {#if rec.status === 'recovered'}<span class="rounded-full bg-warn-soft px-2.5 py-0.5 text-warn">Recovered after a crash</span>{/if}
        <span class="rounded-full border border-line bg-panel px-2.5 py-0.5 text-muted"
          >{rec.speakers.length > 1 ? 'Me + Others' : rec.speakers[0] === 'others' ? 'Others only' : 'Me only'}</span
        >
        <button class="rounded-full border border-line bg-panel px-2.5 py-0.5 text-accent hover:border-accent" onclick={() => act(() => local.openFolder(rec.id))}
          >Show in folder</button
        >
        <button
          class="rounded-full border border-line bg-panel px-2.5 py-0.5 text-accent hover:enabled:border-accent disabled:opacity-40"
          title={busy ? 'Wait for the transcription to finish' : 'Cut off the start or the end, for both speakers or one'}
          disabled={busy || !audioSecs || trimFor === rec.id}
          onclick={() => openTrim(rec.id)}>Trim…</button
        >
      </div>
      <div class="sticky -top-[22px] z-20 -mt-2 bg-linear-to-b from-bg from-85% to-transparent py-2">
        <Player bind:this={player} id={rec.id} speakers={rec.speakers} version={versions[rec.id] ?? 0} bind:time bind:playing bind:duration={audioSecs} />
        <Waveform
          id={rec.id}
          speakers={rec.speakers}
          version={versions[rec.id] ?? 0}
          {time}
          duration={audioSecs}
          onseek={(s) => player?.seek(s, playing)}
          trim={trimFor === rec.id && trimRange ? { range: trimRange, target: trimTarget } : null}
        />
        {#if trimFor === rec.id && audioSecs}
          <TrimBar
            total={audioSecs}
            {time}
            speakers={rec.speakers}
            bind:range={trimRange}
            bind:target={trimTarget}
            busy={trimBusy || busy}
            onsave={(r, target) => saveTrim(rec.id, r, target)}
            oncancel={() => (trimFor = null)}
            onseek={(s) => player?.seek(s, false)}
          />
        {/if}
      </div>
      {#if rec.transcribed}
        <div class="mt-4 mb-3">
          <Segmented
            label="View"
            bind:value={view}
            options={[
              { value: 'transcript', label: 'Transcript' },
              { value: 'summary', label: 'Summary' },
            ]}
          />
        </div>
      {/if}
      {#if rec.transcribed && view === 'summary'}
        <SummaryView id={rec.id} problem={noSummary} transcribing={busy} />
      {:else}
        <TranscriptView
          id={rec.id}
          transcribed={rec.transcribed}
          version={rec.transcript_mtime}
          {busy}
          {time} {playing} onseek={(s) => player?.seek(s)} ondelete={() => deleteTranscript(rec.id)} />
      {/if}
    {:else if loaded}
      <div class="px-6 py-12 text-center text-muted">Select a recording.</div>
    {/if}
  </section>
</div>
