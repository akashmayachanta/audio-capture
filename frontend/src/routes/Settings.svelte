<script lang="ts">
  import { onMount } from 'svelte'
  import Card from '../components/Card.svelte'
  import Field from '../components/Field.svelte'
  import Icon from '../components/Icon.svelte'
  import Segmented from '../components/Segmented.svelte'
  import PromptSettings from '../components/PromptSettings.svelte'
  import Toggle from '../components/Toggle.svelte'
  import { local, type CaptureMode, type Config, type Connection, type DictationSource, type Device, type MicReady, type Models, type PasteMode } from '../lib/api'
  import { joinTriggerApps, splitTriggerApps, type KnownApp } from '../lib/apps'
  import { rebase } from '../lib/config'
  import { addService, choices, duplicateService, LOCAL, PRESETS, problem, summaryAfterAdd, usedBy } from '../lib/connections'
  import { keyOptions } from '../lib/keys'
  import { languageOptions, languageState } from '../lib/languages'
  import { MAX_WORDS, parseWords, wordsNote } from '../lib/words'
  import { clampInt } from '../lib/numbers'

  import MicTest from '../components/MicTest.svelte'
  import ServiceCard from '../components/ServiceCard.svelte'
  import { dirtyTabs, tabFromHash, TABS, type Tab } from '../lib/settingsTabs'
  import type { Theme } from '../lib/theme'
  import type { ComponentProps } from 'svelte'

  let { active = true, theme = $bindable() }: { active?: boolean; theme: Theme } = $props()

  const ICONS: Record<Tab, ComponentProps<typeof Icon>['name']> = {
    recording: 'record',
    autorecord: 'zap',
    dictation: 'mic',
    transcription: 'text',
    summaries: 'text',
    services: 'cloud',
    shortcuts: 'keyboard',
    general: 'gear',
  }
  const THEMES: { value: Theme; label: string }[] = [
    { value: 'system', label: 'Match Windows' },
    { value: 'light', label: 'Light' },
    { value: 'dark', label: 'Dark' },
  ]
  const HOTKEYS = [
    ['start_stop', 'Start / stop recording'],
    ['pause', 'Pause / resume'],
    ['split', 'Split into a new file'],
    ['marker', 'Add a marker'],
  ] as const

  let saved = $state<Config | null>(null)
  let form = $state<Config | null>(null)
  let knownApps: string[] = []
  let known = $state<KnownApp[]>([])
  let custom = $state('')
  /** The Custom words box as typed; `candidate` holds it as a list. */
  let words = $state('')
  let mics = $state<Device[]>([])
  let speakers = $state<Device[]>([])
  let loadError = $state('')
  let saveError = $state('')
  let saving = $state(false)
  let justSaved = $state(false)
  let picking = $state(false)
  type DictationKey = 'hold_key' | 'toggle_key'
  let detecting = $state<DictationKey | ''>('')
  let detectNote = $state<{ field: DictationKey; text: string } | null>(null)

  function adopt(c: Config) {
    saved = structuredClone(c)
    form = structuredClone(c)
    ;({ known, custom } = splitTriggerApps(c.trigger_apps, knownApps))
    words = c.transcription.words.join('\n')
  }

  onMount(async () => {
    try {
      const r = await local.getConfig()
      knownApps = r.known_apps
      adopt(r.config)
    } catch (e) {
      loadError = (e as Error).message
    }
    try {
      ;({ mics, speakers } = await local.devices())
    } catch {
      // device list is optional; the selects still show the saved choice
    }
  })

  /**
   * Picks up what the tray menu (or an editor) wrote to config.toml since the form
   * loaded, keeping unsaved edits. Without it Save would write the old values back.
   */
  async function sync() {
    const fresh = (await local.getConfig()).config
    if (!saved || !candidate) return
    // $state.snapshot: structuredClone throws on reactive proxies.
    const merged = rebase($state.snapshot(saved), $state.snapshot(candidate), fresh)
    saved = fresh
    form = merged
    ;({ known, custom } = splitTriggerApps(merged.trigger_apps, knownApps))
    // Not while typing: an unfinished line would lose its spaces.
    if (parseWords(words).join('\n') !== merged.transcription.words.join('\n')) words = merged.transcription.words.join('\n')
  }

  onMount(() => {
    const onFocus = () => void sync().catch(() => {})
    window.addEventListener('focus', onFocus)
    return () => window.removeEventListener('focus', onFocus)
  })

  let tab = $state(tabFromHash(location.hash))
  const page = $derived(TABS.find((x) => x.id === tab)!)
  onMount(() => {
    const onHash = () => (tab = tabFromHash(location.hash))
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  })

  // Coming back to the tab.
  let wasActive = true // onMount does the first load
  $effect(() => {
    if (active && !wasActive) void sync().catch(() => {})
    wasActive = active
  })

  let models = $state<Models>({ languages: [], download: null })
  let modelError = $state('')
  const language = $derived(form ? languageState(models.languages, models.download, form.transcription.language) : null)

  async function loadModels(ask: () => Promise<Models> = local.models) {
    try {
      models = await ask()
      modelError = ''
    } catch (e) {
      modelError = (e as Error).message
    }
  }
  onMount(() => void loadModels())
  $effect(() => {
    if (!models.download?.running) return
    const timer = setInterval(() => void loadModels(), 500)
    return () => clearInterval(timer)
  })

  const candidate = $derived(
    form
      ? {
          ...form,
          trigger_apps: joinTriggerApps(known, custom),
          transcription: { ...form.transcription, words: parseWords(words) },
          // Same ranges as config.rs `sanitized()`; out-of-range input would otherwise be a 400.
          bitrate_kbps: clampInt(form.bitrate_kbps, 6, 128),
          release_grace_secs: clampInt(form.release_grace_secs, 1, 600),
          min_duration_secs: clampInt(form.min_duration_secs, 0, 3600),
          dictation: {
            ...form.dictation,
            noise_margin_db: clampInt(form.dictation.noise_margin_db, 3, 30),
            min_phrase_secs: clampInt(form.dictation.min_phrase_secs, 0, 14),
          },
        }
      : null,
  )
  const dirty = $derived(!!candidate && JSON.stringify(candidate) !== JSON.stringify(saved))
  const unsaved = $derived(dirtyTabs(saved, candidate))

  async function save() {
    if (!candidate) return
    saving = true
    saveError = ''
    try {
      await sync()
      const r = await local.putConfig(candidate)
      adopt(r.config)
      justSaved = true
      setTimeout(() => (justSaved = false), 2500)
    } catch (e) {
      saveError = (e as Error).message
    }
    saving = false
  }

  function discard() {
    // structuredClone throws on reactive proxies; snapshot first.
    if (saved) adopt($state.snapshot(saved))
    saveError = ''
  }

  async function browse() {
    if (picking) return
    picking = true
    saveError = ''
    try {
      const r = await local.pickFolder()
      if (r.path && form) form.output_dir = r.path
    } catch (e) {
      saveError = `Could not open the folder picker: ${(e as Error).message}`
    }
    picking = false
  }

  /** The service a feature uses, or null for This PC (or a deleted one). */
  const serviceOf = (id: string) => form?.connections.find((c) => c.id === id) ?? null
  const dictService = $derived(form ? serviceOf(form.dictation.service) : null)
  const recService = $derived(form ? serviceOf(form.transcription.service) : null)
  const sumService = $derived(form ? serviceOf(form.summary.service) : null)

  let serviceTesting = $state(false)
  let serviceTest = $state<{ ok: boolean; text: string } | null>(null)

  async function testService(c: Connection) {
    serviceTesting = true
    serviceTest = null
    try {
      const r = await local.speechTest($state.snapshot(c) as Connection)
      serviceTest = { ok: r.ok, text: r.text }
    } catch (e) {
      serviceTest = { ok: false, text: (e as Error).message }
    } finally {
      serviceTesting = false
    }
  }

  function addPreset(e: Event) {
    const select = e.currentTarget as HTMLSelectElement
    const preset = PRESETS.find((p) => p.key === select.value)
    if (preset && form) {
      form.connections = addService(form.connections, preset)
      form.summary.service = summaryAfterAdd(form.summary.service, form.connections)
    }
    select.value = ''
  }

  /** Binds the next key pressed (the window waits about 5 s) to a dictation gesture. */
  async function detect(field: DictationKey) {
    if (detecting) return
    detecting = field
    detectNote = null
    try {
      const { key } = await local.detectKey()
      if (key && form) form.dictation[field] = key.id
      detectNote = {
        field,
        text: key ? `Detected ${key.name}.` : 'No key detected. Some keyboards do not report keys such as Fn to Windows.',
      }
    } catch (e) {
      detectNote = { field, text: `Could not detect a key: ${(e as Error).message}` }
    }
    detecting = ''
  }

  const missing = (id: string, list: Device[]) => id !== '' && !list.some((d) => d.id === id)
  const DICTATION_KEYS: { field: DictationKey; label: string; help: string }[] = [
    { field: 'hold_key', label: 'Hold to talk', help: 'Hold, speak, release to paste.' },
    { field: 'toggle_key', label: 'Double-tap for hands-free', help: 'Double-tap to start, again to paste.' },
  ]

  const DICTATION_SOURCES: { value: DictationSource; label: string }[] = [
    { value: 'mic', label: 'Microphone' },
    { value: 'system', label: 'System audio' },
  ]
  const PASTE_MODES: { value: PasteMode; label: string }[] = [
    { value: 'live', label: 'While I speak' },
    { value: 'end', label: 'When I finish' },
  ]
  const MIC_READY: { value: MicReady; label: string }[] = [
    { value: 'off', label: 'Off' },
    { value: 'recent', label: 'For 5 min after use' },
    { value: 'always', label: 'Always' },
  ]

  const MODES: { value: CaptureMode; label: string }[] = [
    { value: 'both', label: 'Mic + system audio' },
    { value: 'mic', label: 'Mic only' },
    { value: 'system', label: 'System audio only' },
  ]
</script>

{#snippet masterToggle(label: string, on: boolean, set: (v: boolean) => void)}
  <div class="flex flex-none items-center gap-3 rounded-xl border border-line bg-panel py-2 pr-2.5 pl-4 shadow-card">
    <span class={['text-[13px] font-medium', on ? 'text-fg' : 'text-muted']}>{on ? 'On' : 'Off'}</span>
    <Toggle {label} hideLabel bind:checked={() => on, set} />
  </div>
{/snippet}

{#snippet hotkeyInput(key: keyof Config['hotkeys'], placeholder: string)}
  <input class="input w-52 font-mono text-[13px]" {placeholder} bind:value={form!.hotkeys[key]} spellcheck="false" />
{/snippet}

<div class="grid h-full min-h-0 grid-cols-[212px_1fr] lg:grid-cols-[244px_1fr]">
  <aside class="flex min-h-0 flex-col border-r border-line bg-panel">
    <a href="#/recordings" class="mx-2.5 mt-3 flex h-9 items-center gap-2 rounded-lg px-2 text-muted no-underline hover:bg-panel-2 hover:text-fg">
      <span class="rotate-180"><Icon name="chevron" size={16} /></span>Recordings
    </a>
    <h1 class="m-0 px-5 pt-3 pb-3 text-[17px] font-semibold tracking-tight">Settings</h1>
    <nav class="flex flex-col gap-0.5 overflow-y-auto px-2.5" aria-label="Settings sections">
      {#each TABS as section (section.id)}
        {@const current = tab === section.id}
        <a
          href={`#/settings/${section.id}`}
          aria-current={current ? 'page' : undefined}
          class={[
            'relative flex h-9 items-center gap-3 rounded-lg px-3 text-fg no-underline transition-colors',
            current ? 'bg-accent-soft font-medium' : 'text-muted hover:bg-panel-2 hover:text-fg',
          ]}
        >
          {#if current}<span class="absolute inset-y-2 left-0 w-[3px] rounded-full bg-accent"></span>{/if}
          <span class={current ? 'text-accent' : ''}><Icon name={ICONS[section.id]} size={18} /></span>
          <span class="flex-1 truncate">{section.label}</span>
          {#if unsaved.has(section.id)}<span class="size-2 rounded-full bg-accent" title="Unsaved changes"></span>{/if}
        </a>
      {/each}
    </nav>
    <p class="mt-auto px-5 py-4 text-[12px] leading-snug text-faint">Changes apply to the tray as soon as you save.</p>
  </aside>

  <div class="flex min-h-0 min-w-0 flex-col">
    <div class="min-h-0 flex-1 overflow-y-auto">
      <div class="flex max-w-[880px] flex-col gap-7 px-6 pt-8 pb-12 lg:px-12">
        <header class="flex items-start justify-between gap-6">
          <div class="min-w-0">
            <h2 class="m-0 text-[26px] font-semibold tracking-tight">{page.label}</h2>
            <p class="mt-1 text-muted">{page.description}</p>
          </div>
          {#if form && tab === 'autorecord'}
            {@render masterToggle('Auto-record', form.auto_record, (v) => (form!.auto_record = v))}
          {:else if form && tab === 'dictation'}
            {@render masterToggle('Dictation', form.dictation.enabled, (v) => (form!.dictation.enabled = v))}
          {:else if form && tab === 'services'}
            <select class="input w-56 flex-none" aria-label="Add service" onchange={addPreset}>
              <option value="">+ Add service…</option>
              {#each PRESETS as p (p.key)}<option value={p.key}>{p.label}</option>{/each}
            </select>
          {/if}
        </header>

        {#if loadError}
          <div class="hint"><Icon name="alert" size={16} /> Could not read settings: {loadError}</div>
        {/if}

        {#if form && tab === 'recording'}
          <Card title="Capture" description="Your microphone is recorded as “Me”, what your speakers play as “Others”.">
            <Field label="Record">
              <Segmented label="Record" bind:value={form.capture_mode} options={MODES} />
            </Field>
            <Field label="Microphone">
              <select class="input w-72" bind:value={form.mic_device} disabled={form.capture_mode === 'system'}>
                <option value="">Windows default</option>
                {#each mics as d (d.id)}<option value={d.id}>{d.name}</option>{/each}
                {#if missing(form.mic_device, mics)}<option value={form.mic_device}>(device not connected)</option>{/if}
              </select>
            </Field>
            <Field label="Speakers" help="The device your meeting app plays to.">
              <select class="input w-72" bind:value={form.system_device} disabled={form.capture_mode === 'mic'}>
                <option value="">Windows default</option>
                {#each speakers as d (d.id)}<option value={d.id}>{d.name}</option>{/each}
                {#if missing(form.system_device, speakers)}<option value={form.system_device}>(device not connected)</option>{/if}
              </select>
            </Field>
          </Card>

          <Card title="Storage">
            <Field label="Recordings folder" stack>
              <input class="input min-w-[240px] flex-1" bind:value={form.output_dir} spellcheck="false" />
              <button class="btn" onclick={browse} disabled={picking}><Icon name="folder" size={16} /> Browse…</button>
            </Field>
            <Field label="Quality" help="Bitrate per channel. 24 kbps is plenty for speech.">
              <input class="input w-20" type="number" min="6" max="128" bind:value={form.bitrate_kbps} />
              <span class="w-9 text-muted">kbps</span>
            </Field>
          </Card>
        {/if}

        {#if form && tab === 'autorecord'}
          <div class={['flex flex-col gap-7 transition-opacity', !form.auto_record && 'pointer-events-none opacity-50']}>
            <Card title="Meeting apps" description="Recording starts when one of these takes the microphone.">
              <Field label="Apps" stack>
                {#each known as k (k.name)}
                  <button
                    type="button"
                    class={[
                      'inline-flex items-center gap-1.5 rounded-full border px-3 py-1 text-[13px] transition-colors',
                      k.on ? 'border-accent bg-accent-soft text-fg' : 'border-line-strong text-muted hover:border-faint hover:text-fg',
                    ]}
                    aria-pressed={k.on}
                    onclick={() => (k.on = !k.on)}
                  >
                    {#if k.on}<Icon name="check" size={14} />{/if}{k.name}
                  </button>
                {/each}
              </Field>
              <Field label="Other apps" help="Exe names, comma-separated.">
                <input class="input w-72" placeholder="Discord, Signal" bind:value={custom} spellcheck="false" />
              </Field>
            </Card>

            <Card title="Timing">
              <Field label="Stop after" help="How long the mic must be free before the recording ends.">
                <input class="input w-20" type="number" min="1" max="600" bind:value={form.release_grace_secs} />
                <span class="w-9 text-muted">sec</span>
              </Field>
              <Field label="Discard shorter than" help="Auto recordings shorter than this are deleted.">
                <input class="input w-20" type="number" min="0" max="3600" bind:value={form.min_duration_secs} />
                <span class="w-9 text-muted">sec</span>
              </Field>
            </Card>
          </div>
        {/if}

        {#if form && tab === 'dictation'}
          <div class={['flex flex-col gap-7 transition-opacity', !form.dictation.enabled && 'pointer-events-none opacity-50']}>
            <Card title="Keys" description="Esc cancels a dictation.">
              {#each DICTATION_KEYS as k (k.field)}
                <Field label={k.label} help={k.help}>
                  <select class="input w-52" bind:value={form.dictation[k.field]} disabled={!!detecting}>
                    {#each keyOptions(form.dictation[k.field]) as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
                  </select>
                  <button class="btn w-[104px] justify-center" onclick={() => detect(k.field)} disabled={!!detecting}
                    >{detecting === k.field ? 'Press a key…' : 'Detect…'}</button
                  >
                  {#if detectNote?.field === k.field}<span class="basis-full text-right text-[12.5px] text-muted">{detectNote.text}</span>{/if}
                </Field>
              {/each}
              <Field label="Hands-free shortcut" help="Starts and stops hands-free dictation from anywhere.">
                {#if form.hotkeys.dictation}
                  <kbd class="rounded-md border border-line-strong bg-panel-2 px-2 py-0.5 font-mono text-[12.5px]">{form.hotkeys.dictation}</kbd>
                {:else}
                  <span class="text-muted">None</span>
                {/if}
                <a href="#/settings/shortcuts" class="text-[13px] text-accent no-underline hover:underline">Change</a>
              </Field>
            </Card>

            <Card title="Speech">
              <Field label="Service" help="Where your speech is turned into text.">
                <select class="input w-60" bind:value={form.dictation.service} onchange={() => (serviceTest = null)}>
                  {#each choices(form.connections, 'dictation', form.dictation.service) as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
                </select>
                {#if dictService}
                  <button class="btn" onclick={() => testService(dictService)} disabled={serviceTesting}>{serviceTesting ? 'Testing…' : 'Test'}</button>
                {/if}
                {#if dictService && problem(dictService)}
                  <span class="basis-full text-right text-[12.5px] text-danger">{problem(dictService)}</span>
                {:else if serviceTest}
                  <span class={['basis-full text-right text-[12.5px]', serviceTest.ok ? 'text-ok' : 'text-danger']}>{serviceTest.text}</span>
                {/if}
              </Field>
              {#if dictService?.kind === 'http'}
                <Field label="Send phrases while I talk" help="Off: the whole dictation is sent when you stop.">
                  <Toggle label="Send phrases while I talk" hideLabel bind:checked={form.dictation.api_phrases} />
                </Field>
              {/if}
              {#if form.dictation.service === LOCAL}
                <Field label="Paste the text" help="Hands-free only. Hold to talk always pastes on release.">
                  <Segmented label="Paste the text" bind:value={form.dictation.paste_mode} options={PASTE_MODES} />
                </Field>
                <div class="text-[12.5px] text-muted">
                  Nothing is sent anywhere. What you say shows above the waveform and corrects itself until the sentence is
                  finished. The language and your custom words are in
                  <a href="#/settings/transcription" class="text-accent no-underline hover:underline">Transcription</a>.
                </div>
              {/if}
              <div class="text-[12.5px] text-muted">
                <a href="#/settings/services" class="text-accent no-underline hover:underline">Manage services</a>
              </div>
            </Card>

            <Card title="Audio">
              <Field label="Audio input" help="System audio transcribes what your speakers play: handy for testing with a video.">
                <Segmented label="Audio input" bind:value={form.dictation.source} options={DICTATION_SOURCES} />
              </Field>
              {#if form.dictation.source === 'mic'}
                <Field
                  label="Keep the mic ready"
                  help={form.dictation.mic_ready === 'off'
                    ? 'The mic opens when you press the key, so the first words may be lost.'
                    : 'Windows shows the mic as in use. Only the last 0.3 s is held, and nothing is sent until you press the key.'}
                >
                  <Segmented label="Keep the mic ready" bind:value={form.dictation.mic_ready} options={MIC_READY} />
                </Field>
              {/if}
              <Field label="Keep the audio" help="Saved in the “dictation” folder inside the recordings folder.">
                <Toggle label="Keep the audio of each dictation" hideLabel bind:checked={form.dictation.keep_audio} />
              </Field>
            </Card>

            {#if form.dictation.service !== LOCAL}
            <Card title="Fine-tuning" description="Try changes with the microphone test below.">
              <Field label="Shortest phrase" help="A pause sends the phrase only once it is this long. 0 = every pause; 2 s pauses always send.">
                <input class="input w-20" type="number" min="0" max="14" bind:value={form.dictation.min_phrase_secs} />
                <span class="w-9 text-muted">sec</span>
              </Field>
              <Field label="Speech margin" help="How far your voice must rise above room noise. Raise it if phrases never end; lower it if quiet words are missed.">
                <input class="input w-20" type="number" min="3" max="30" bind:value={form.dictation.noise_margin_db} />
                <span class="w-9 text-muted">dB</span>
              </Field>
            </Card>
            {/if}

            {#if form.dictation.source === 'mic'}
              <MicTest device={form.mic_device} margin={clampInt(form.dictation.noise_margin_db, 3, 30)} phrases={form.dictation.service !== LOCAL} {active} />
            {/if}
          </div>
        {/if}

        {#if form && tab === 'transcription'}
          <Card title="Service">
            <Field label="Transcribe with" help="This PC works offline; nothing is sent anywhere.">
              <select class="input w-60" bind:value={form.transcription.service}>
                {#each choices(form.connections, 'recordings', form.transcription.service) as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
              </select>
              {#if recService && problem(recService)}
                <span class="basis-full text-right text-[12.5px] text-danger">{problem(recService)}</span>
              {/if}
            </Field>
            <div class="text-[12.5px] text-muted">
              <a href="#/settings/services" class="text-accent no-underline hover:underline">Manage services</a>
            </div>
          </Card>
        {/if}

        {#if form && tab === 'transcription'}
          <Card title="This PC" description="Built into AudCap (TinyASR). Used for recordings and for dictation.">
            <Field label="Language" help="The language spoken. Auto detects English, Hindi or Telugu, once per dictation and once per side of a recording. A download comes from Hugging Face, once; after that it works offline.">
              <select class="input w-60" bind:value={form.transcription.language}>
                {#each languageOptions(models.languages, form.transcription.language) as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
              </select>
              {#if language?.is === 'downloading'}
                <span class="basis-full text-right text-[12.5px] text-muted">Downloading… {language.percent}%</span>
              {:else if language?.is === 'missing'}
                <button
                  class="btn"
                  disabled={language.busy}
                  onclick={() => form && void loadModels(() => local.downloadModel(form!.transcription.language.toLowerCase()))}
                >
                  Download ({language.mb} MB)
                </button>
                <span class={['basis-full text-right text-[12.5px]', language.error ? 'text-danger' : 'text-muted']}>
                  {language.error || (language.busy ? 'Another language is downloading.' : 'Download it before you dictate or transcribe in this language.')}
                </span>
              {/if}
              {#if modelError}<span class="basis-full text-right text-[12.5px] text-danger">{modelError}</span>{/if}
            </Field>
            <Field
              stack
              label="Custom words"
              help="Names, products and terms it should listen for, spelled the way you want them written. One per line. Add only words it gets wrong."
            >
              <textarea
                class="input h-36 w-full resize-y leading-relaxed"
                aria-label="Custom words"
                spellcheck="false"
                placeholder={'Priyanka\nPostgreSQL\npull request'}
                bind:value={words}
              ></textarea>
              <span class={['text-[12.5px]', parseWords(words).length > MAX_WORDS ? 'text-danger' : 'text-muted']}>{wordsNote(parseWords(words))}</span>
            </Field>
          </Card>
        {/if}

        {#if form && tab === 'summaries'}
          <Card title="Service" description="The transcript is sent to this service.">
            <Field label="Summarize with" help="An LLM from Settings → Services.">
              <select class="input w-60" bind:value={form.summary.service}>
                {#each choices(form.connections, 'summary', form.summary.service) as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
              </select>
              {#if sumService && problem(sumService)}
                <span class="basis-full text-right text-[12.5px] text-danger">{problem(sumService)}</span>
              {/if}
            </Field>
            <div class="text-[12.5px] text-muted">
              <a href="#/settings/services" class="text-accent no-underline hover:underline">Manage services</a>
            </div>
          </Card>
          <PromptSettings />
        {/if}

        {#if form && tab === 'services'}
          {#each form.connections as c, i (c.id)}
            <ServiceCard
              bind:connection={form.connections[i]}
              usedBy={usedBy(form, c.id)}
              ondelete={() => form && (form.connections = form.connections.filter((x) => x.id !== c.id))}
              onduplicate={() => form && (form.connections = duplicateService(form.connections, c.id))}
            />
          {:else}
            <div class="flex flex-col items-center gap-2 rounded-xl border border-dashed border-line-strong px-6 py-12 text-center">
              <span class="text-faint"><Icon name="cloud" size={28} /></span>
              <p class="m-0 font-medium">No services yet</p>
              <p class="m-0 text-[12.5px] text-muted">Until you add one, everything runs on this PC. Use “Add service” above.</p>
            </div>
          {/each}
        {/if}

        {#if form && tab === 'shortcuts'}
          <Card title="Recording">
            {#each HOTKEYS as [key, label] (key)}
              <Field {label}>{@render hotkeyInput(key, 'e.g. ctrl+alt+R')}</Field>
            {/each}
          </Card>
          <Card title="Dictation">
            <Field label="Hands-free dictation" help="Starts and stops hands-free dictation.">{@render hotkeyInput('dictation', 'e.g. ctrl+alt+D')}</Field>
            <div class="text-[12.5px] text-muted">
              The hold-to-talk and double-tap keys are on the <a href="#/settings/dictation" class="text-accent no-underline hover:underline">Dictation</a> page.
            </div>
          </Card>
        {/if}

        {#if form && tab === 'general'}
          <Card title="Startup">
            <Field label="Start with Windows" help="Start AudCap in the tray when you sign in.">
              <Toggle label="Start AudCap when I sign in to Windows" hideLabel bind:checked={form.start_with_windows} />
            </Field>
          </Card>
          <Card title="Appearance">
            <Field label="Theme" help="Applies right away. No need to save.">
              <Segmented label="Theme" bind:value={theme} options={THEMES} />
            </Field>
          </Card>
        {/if}
      </div>
    </div>

    {#if dirty || saveError || justSaved}
      <div class="flex flex-none items-center gap-3 border-t border-line bg-panel px-6 py-3 lg:px-10">
        {#if saveError}
          <span class="flex min-w-0 flex-1 items-center gap-1.5 text-[13px] text-danger"><Icon name="alert" size={16} /> {saveError}</span>
        {:else if dirty}
          <span class="flex flex-1 items-center gap-2 text-[13px] text-muted"
            ><span class="size-2 rounded-full bg-accent"></span>Unsaved changes</span
          >
        {:else}
          <span class="flex flex-1 items-center gap-1.5 text-[13px] text-ok"><Icon name="check" size={16} /> Saved</span>
        {/if}
        {#if dirty}
          <button class="btn" onclick={discard} disabled={saving}>Discard</button>
          <button class="btn btn-primary" onclick={save} disabled={saving}>{saving ? 'Saving…' : 'Save'}</button>
        {/if}
      </div>
    {/if}
  </div>
</div>
