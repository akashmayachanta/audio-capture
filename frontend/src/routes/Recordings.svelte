<script lang="ts">
  import { onMount } from 'svelte'
  import Icon from '../components/Icon.svelte'
  import Menu from '../components/Menu.svelte'
  import Player from '../components/Player.svelte'
  import RecordingList from '../components/RecordingList.svelte'
  import ServiceButton from '../components/ServiceButton.svelte'
  import SummaryView from '../components/SummaryView.svelte'
  import TranscriptView from '../components/TranscriptView.svelte'
  import TrimBar from '../components/TrimBar.svelte'
  import Waveform from '../components/Waveform.svelte'
  import type { TrimRange, TrimTarget } from '../lib/trim'
  import { local, transcriber } from '../lib/api'
  import { recordingsRoute, summaryProblem } from '../lib/connections'
  import { dayLabel, longDate } from '../lib/format'
  import type { Listen } from '../lib/listen'
  import { isBusy, mergeRecordings, note, playerAction, progressLabel, sameFolder, transcribeProblem, type Job, type LocalRecording, type Row } from '../lib/recordings'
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
  let listen = $state<Listen>('all')
  let page: HTMLElement | undefined = $state()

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
  const busy = $derived(!!rec && isBusy(rec))
  const failed = $derived(rec?.job?.state === 'error' ? rec.job.error || 'unknown error' : '')
  const folderMismatch = $derived(!!(t.online && t.state && outputDir && !sameFolder(t.state.recordings_dir, outputDir)))
  const blocked = $derived(transcribeProblem({ uses, online: t.online, folderMismatch, modelReady: !!t.state?.engine.active, serviceProblem: apiProblem }))
  const BLOCKED = {
    loading: 'Reading the settings…',
    service: 'Set up the service in Settings → Transcription',
    offline: 'The transcriber on this PC is not running',
    folder: 'The transcriber reads another folder than AudCap saves to',
    model: 'No transcription model is loaded',
  }

  function select(id: string) {
    if (id === selected) return
    selected = id
    listen = 'all'
    trimFor = null
    page?.scrollTo(0, 0)
  }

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

  const title = (r: LocalRecording) => (r.started ? `${dayLabel(new Date(r.started_iso), new Date())}, ${r.started.slice(11)}` : r.file)
  const subtitle = (r: LocalRecording) => [r.started && longDate(new Date(r.started_iso)), note(r)].filter(Boolean).join(' · ')

  const menu = (r: Row) => [
    { label: 'Show in folder', onclick: () => void act(() => local.openFolder(r.id)) },
    {
      label: 'Trim…',
      title: busy ? 'Wait for the transcription to finish' : 'Cut off the start or the end, for both speakers or one',
      disabled: busy || !audioSecs || trimFor === r.id,
      onclick: () => openTrim(r.id),
    },
    ...(r.transcribed ? [{ label: 'Delete transcript', disabled: busy, onclick: () => deleteTranscript(r.id) }] : []),
    { label: 'Delete recording', danger: true, disabled: busy, onclick: () => deleteRecording(r.id) },
  ]
</script>

{#snippet why()}
  {#if blocked === 'service'}
    <div class="hint">
      <Icon name="alert" size={16} />
      <span><a href="#/settings/transcription">Set up the service in Settings → Transcription.</a><br />{apiProblem}</span>
    </div>
  {:else if blocked === 'offline'}
    <div class="hint hint-neutral items-center">
      <span class="flex-1">{tx.service.phase === 'starting' ? 'Starting the transcriber…' : 'The transcriber on this PC is not running.'}</span>
      <ServiceButton {tx} small />
    </div>
    {#if tx.service.failure}
      <div class="hint"><Icon name="alert" size={16} /> <span class="whitespace-pre-wrap">{tx.service.failure}</span></div>
    {/if}
  {:else if blocked === 'folder'}
    <div class="hint">
      <Icon name="alert" size={16} />
      <span
        >The transcriber reads <code class="font-mono text-[11.5px] break-all">{t.state?.recordings_dir}</code> but AudCap saves to
        <code class="font-mono text-[11.5px] break-all">{outputDir}</code>. Point both at the same folder to transcribe.</span
      >
    </div>
  {:else if blocked === 'model'}
    <div class="hint hint-neutral"><span><a href="#/settings/transcription">Load a transcription model in Settings</a> to transcribe.</span></div>
  {/if}
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[232px_minmax(0,1fr)] lg:grid-cols-[272px_minmax(0,1fr)]">
  <aside class="flex min-h-0 flex-col border-r border-line bg-panel">
    <header class="flex items-center justify-between pt-3 pr-2.5 pb-1 pl-[18px]">
      <div class="flex items-center gap-2.5 text-[15px] font-semibold tracking-tight">
        <!-- Same mark as the tray and exe icon (backend/recorder/src/icon.rs). -->
        <svg class="size-[22px] text-brand" viewBox="0 0 100 100" aria-hidden="true">
          <rect x="3" y="3" width="94" height="94" rx="24" fill="currentColor" />
          <g fill="#fff"><rect x="22.0" y="37" width="6.2" height="26" rx="3.1" /><rect x="34.5" y="27" width="6.2" height="46" rx="3.1" /><rect x="46.9" y="19" width="6.2" height="62" rx="3.1" /><rect x="59.3" y="27" width="6.2" height="46" rx="3.1" /><rect x="71.8" y="37" width="6.2" height="26" rx="3.1" /></g>
        </svg>AudCap
      </div>
      <button class="icon-btn" title="Open recordings folder" aria-label="Open recordings folder" onclick={() => act(() => local.openFolder())}>
        <Icon name="folder" />
      </button>
    </header>

    <nav class="min-h-0 flex-1 overflow-y-auto pb-3" aria-label="Recordings">
      {#if loadError}
        <div class="px-[18px] py-8 text-muted">Could not list recordings: {loadError}</div>
      {:else if loaded && rows.length === 0}
        <div class="px-[18px] py-8 text-muted">No recordings yet in<br /><code class="font-mono text-[11.5px] break-all">{outputDir}</code></div>
      {:else}
        <RecordingList {rows} {selected} onselect={select} ondelete={deleteRecording} />
      {/if}
    </nav>

    <div class="border-t border-line p-2">
      <a href="#/settings" class="flex h-[38px] items-center gap-2.5 rounded-lg px-2.5 text-muted no-underline hover:bg-panel-2 hover:text-fg"><Icon name="gear" />Settings</a>
    </div>
  </aside>

  <section class="flex min-h-0 min-w-0 flex-col">
    <div class="min-h-0 flex-1 overflow-y-auto px-6 pt-6 pb-10 lg:px-10 lg:pt-8" bind:this={page}>
      <div class="mx-auto max-w-[760px]">
        {#if actionError}
          <div class="hint mb-4"><Icon name="alert" size={16} /> <span>{actionError}</span></div>
        {/if}
        {#if apiError && uses === 'api'}
          <div class="hint mb-4"><Icon name="alert" size={16} /> <span>{apiError}</span></div>
        {/if}
        {#if rec}
          <header class="flex items-start justify-between gap-4">
            <div class="min-w-0">
              <h1 class="m-0 text-[24px] leading-tight font-semibold tracking-tight break-words">{title(rec)}</h1>
              <p class="mt-1 text-muted">{subtitle(rec)}</p>
            </div>
            <Menu label="More actions" items={menu(rec)} />
          </header>

          {#if busy}
            <div class="mt-8">
              <div class="text-[15px]">{rec.job!.state === 'queued' ? 'Waiting to be transcribed' : `Transcribing, ${progressLabel(rec.job!)}`}</div>
              <div class="mt-3 h-1 overflow-hidden rounded-full bg-line" title={rec.job!.phase}>
                <div class="h-full bg-accent transition-[width] duration-500" style={`width:${Math.round(rec.job!.progress * 100)}%`}></div>
              </div>
              <p class="mt-3 text-muted">
                {rec.transcribed ? 'The transcript below is replaced when it is done.' : 'You can play the recording or open another one meanwhile.'}
              </p>
            </div>
          {:else if failed}
            <div class="hint mt-5"><Icon name="alert" size={16} /> <span class="whitespace-pre-wrap">The transcription failed: {failed}</span></div>
          {/if}

          {#if rec.transcribed}
            <div class="mt-5 flex gap-6 border-b border-line">
              {#each [['transcript', 'Transcript'], ['summary', 'Summary']] as const as [key, label] (key)}
                <button
                  class={['-mb-px h-10 border-b-2 font-semibold', view === key ? 'border-accent' : 'border-transparent text-muted hover:text-fg']}
                  aria-pressed={view === key}
                  onclick={() => (view = key)}>{label}</button
                >
              {/each}
            </div>
            {#if view === 'summary'}
              <SummaryView id={rec.id} problem={noSummary} transcribing={busy} />
            {:else}
              <TranscriptView
                id={rec.id}
                transcribed={rec.transcribed}
                version={rec.transcript_mtime}
                speakers={rec.speakers}
                {listen}
                {time}
                {playing}
                onseek={(s) => player?.seek(s)}
              />
            {/if}
          {:else if !busy}
            <div class="mt-8 flex flex-col gap-3">
              <p class="text-[15px] text-muted">This recording has no transcript yet.{blocked ? '' : ' Press Transcribe in the player to make one.'}</p>
              {@render why()}
            </div>
          {/if}
        {:else if loaded}
          <div class="py-12 text-center text-muted">{rows.length ? 'Select a recording.' : 'Your recordings appear here.'}</div>
        {/if}
      </div>
    </div>

    {#if rec}
      {@const trimming = trimFor === rec.id && !!audioSecs}
      {@const action = playerAction(rec)}
      <footer class="relative flex-none border-t border-line bg-panel px-4 pt-3 pb-2.5 lg:px-6">
        <Waveform
          id={rec.id}
          speakers={rec.speakers}
          version={versions[rec.id] ?? 0}
          {time}
          duration={audioSecs}
          bind:listen
          onseek={(s) => player?.seek(s, playing)}
          trim={trimming && trimRange ? { range: trimRange, target: trimTarget } : null}
        />
        <Player bind:this={player} id={rec.id} speakers={rec.speakers} version={versions[rec.id] ?? 0} {listen} {trimming} bind:time bind:playing bind:duration={audioSecs}>
          {#if trimming}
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
          {:else if action === 'cancel'}
            <button class="btn h-[38px] w-[116px] justify-center" title="Cancel the transcription" onclick={() => cancel(rec.job!)}>Cancel</button>
          {:else}
            <button
              class={['btn h-[38px] w-[116px] justify-center', action === 'transcribe' && 'btn-primary']}
              disabled={!!blocked}
              title={blocked ? BLOCKED[blocked] : action === 'redo' ? 'Transcribe this recording again' : undefined}
              onclick={() => transcribe(rec.id)}>{action === 'redo' ? 'Redo' : 'Transcribe'}</button
            >
          {/if}
        </Player>
      </footer>
    {/if}
  </section>
</div>
