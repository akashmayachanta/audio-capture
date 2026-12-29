<script module lang="ts">
  import { lastPrompt, type Draft, type Prompt } from '../lib/prompts'

  type Run = { busy: boolean; error: string; /** the details are asked again */ again: boolean; /** undefined = not read yet, null = none */ markdown: string | null | undefined }
  type Details = { subject: string; attendees: string; absent: string }

  // Kept while the window is open: a summary goes on while another recording, another
  // prompt or the transcript is shown. Runs are per recording and prompt.
  const runs = new Map<string, Run>()
  const details = new Map<string, Details>()
  function kept<T>(map: Map<string, T>, key: string, fresh: T): T {
    if (!map.has(key)) map.set(key, fresh)
    return map.get(key)!
  }
  function runOf(id: string, prompt: string): Run {
    const run: Run = $state({ busy: false, error: '', again: false, markdown: undefined })
    return kept(runs, `${prompt}|${id}`, run)
  }
  function detailsOf(id: string): Details {
    const d: Details = $state({ subject: '', attendees: '', absent: '' })
    return kept(details, id, d)
  }

  /** `from`: the prompt the draft was opened from. */
  const shared: { prompts: Prompt[]; /** the recording `made` is about */ madeFor: string; wanted: string | null; draft: Draft | null; from: Prompt | null } = $state({
    prompts: [],
    madeFor: '',
    wanted: lastPrompt(),
    draft: null,
    from: null,
  })
</script>

<script lang="ts">
  import { local } from '../lib/api'
  import { changed, draftOf, fieldsFor, NEW_DRAFT, pick, rememberPrompt } from '../lib/prompts'
  import { splitEmail, toHtml, toPasteHtml, toText } from '../lib/summary'
  import Icon from './Icon.svelte'
  import PromptEditor from './PromptEditor.svelte'

  /** `problem`: why no summary can be made (no LLM picked); empty = ready. */
  let { id, problem, transcribing }: { id: string; problem: string; transcribing: boolean } = $props()

  const recId = $derived(id)
  const prompt = $derived(pick(shared.prompts, shared.wanted))
  const promptId = $derived(prompt?.id ?? '')
  const run = $derived(promptId ? runOf(recId, promptId) : null)
  const form = $derived(detailsOf(recId))
  const fields = $derived(prompt ? fieldsFor(prompt) : { absent: false, subject: false })
  const parts = $derived(run?.markdown ? splitEmail(run.markdown) : null)
  let copied = $state('')
  let error = $state('')
  let saving = $state(false)

  async function load(rec: string) {
    try {
      const prompts = await local.prompts(rec)
      if (rec !== recId) return
      shared.prompts = prompts
      shared.madeFor = rec
      error = ''
    } catch (e) {
      error = `Could not read the prompts: ${(e as Error).message}`
    }
  }

  $effect(() => void load(recId))

  $effect(() => {
    const r = run
    copied = ''
    if (!r || r.markdown !== undefined) return
    local
      .summary(recId, promptId)
      .then((md) => (r.markdown ??= md))
      .catch((e) => (r.error = `Could not read the summary: ${(e as Error).message}`))
  })

  /** Asks before an edit is lost. */
  function leaveEditor(): boolean {
    if (shared.draft && changed(shared.draft, shared.from) && !confirm('Discard your changes to this prompt?')) return false
    shared.draft = null
    return true
  }

  function choose(p: string) {
    if (!leaveEditor()) return
    shared.wanted = p
    rememberPrompt(p)
  }

  function edit(p: Prompt | null) {
    if (!leaveEditor()) return
    shared.from = p
    shared.draft = p ? draftOf(p) : { ...NEW_DRAFT }
  }

  async function change(f: () => Promise<string>) {
    saving = true
    error = ''
    try {
      const next = await f()
      shared.draft = null
      shared.wanted = next
      rememberPrompt(next)
      await load(recId)
    } catch (e) {
      error = (e as Error).message
    }
    saving = false
  }

  function undo() {
    const p = shared.from
    if (!p || !confirm(p.builtin ? `Reset “${p.name}” to how it came with AudCap?` : `Delete the prompt “${p.name}”?`)) return
    void change(async () => {
      await local.deletePrompt(p.id)
      return p.id
    })
  }

  async function summarize(e: Event) {
    e.preventDefault()
    const [r, rec, p] = [run, recId, promptId]
    if (!r || r.busy || problem || transcribing) return
    r.busy = true
    r.error = ''
    copied = ''
    try {
      r.markdown = await local.summarize(rec, p, {
        attendees: form.attendees,
        absent: fields.absent ? form.absent : '',
        subject: fields.subject ? form.subject : '',
      })
      r.again = false
      if (rec === recId) await load(rec)
    } catch (e) {
      r.error = (e as Error).message
    }
    r.busy = false
  }

  /**
   * As HTML too, so the table and the bold text survive in Outlook and Teams. The copy
   * event, not navigator.clipboard: WebView2 refuses that one here.
   */
  function copy(text: string) {
    const put = (e: ClipboardEvent) => {
      e.preventDefault()
      e.clipboardData?.setData('text/html', toPasteHtml(text))
      e.clipboardData?.setData('text/plain', toText(text))
    }
    document.addEventListener('copy', put, { once: true })
    copied = document.execCommand('copy') ? 'Copied' : 'Could not copy'
    document.removeEventListener('copy', put)
    setTimeout(() => (copied = ''), 2500)
  }
</script>

{#snippet field(label: string, key: keyof Details, placeholder: string)}
  <label class="flex flex-col gap-1.5 text-muted"
    >{label}<input class="input h-[38px] text-fg" bind:value={form[key]} {placeholder} spellcheck="false" autocomplete="off" /></label
  >
{/snippet}

<div class="mt-5 grid gap-x-9 gap-y-5 lg:grid-cols-[196px_minmax(0,1fr)]">
  <div class="-ml-2.5 flex flex-wrap content-start gap-0.5 lg:flex-col lg:flex-nowrap" role="group" aria-label="Kind of summary">
    {#each shared.prompts as p (p.id)}
      {@const on = p.id === promptId && !(shared.draft && !shared.from)}
      <button
        class={['flex min-h-[38px] items-center gap-2 rounded-lg px-2.5 py-1.5 text-left', on ? 'bg-sel' : 'hover:bg-panel-2']}
        aria-pressed={on}
        onclick={() => choose(p.id)}
      >
        <span class="min-w-0 flex-1 break-words">{p.name}</span>
        {#if p.made && shared.madeFor === recId}<span class="text-muted" title="Already made"><Icon name="check" size={15} /></span>{/if}
      </button>
    {/each}
    <button class="flex h-[38px] items-center rounded-lg px-2.5 font-semibold text-accent hover:bg-panel-2 lg:mt-1.5" onclick={() => edit(null)}>New prompt</button>
  </div>

  <div class="min-w-0">
    {#if error}
      <div class="hint mb-3"><Icon name="alert" size={16} /> <span>{error}</span></div>
    {/if}
    {#if shared.draft}
      <PromptEditor
        bind:draft={shared.draft}
        undo={!shared.from ? '' : !shared.from.builtin ? 'Delete prompt' : shared.from.edited ? 'Reset to original' : ''}
        busy={saving}
        onsave={() => change(() => local.savePrompt(shared.draft!))}
        oncancel={leaveEditor}
        onundo={undo}
      />
    {:else if prompt && run}
      {#if problem}
        <div class="hint mb-3"><Icon name="alert" size={16} /> <span>{problem} <a href="#/settings/services">Open Services</a></span></div>
      {/if}
      {#if run.error}
        <div class="hint mb-3"><Icon name="alert" size={16} /> <span class="whitespace-pre-wrap">{run.error}</span></div>
      {/if}
      {#if run.busy}
        <p class="mt-1.5 text-[15px] text-muted">Writing the summary. Keep this window open.</p>
      {:else if parts && !run.again}
        <div class="mb-2 flex flex-wrap items-center justify-end gap-1">
          {#if copied}<span class="mr-1 text-[12.5px] text-muted">{copied}</span>{/if}
          <button class="quiet-btn" onclick={() => edit(prompt)}>Edit prompt</button>
          <button class="quiet-btn" onclick={() => (run.again = true)}>Make again</button>
          <button class="btn" onclick={() => copy(parts.email)} title="Paste into Outlook or Teams">Copy</button>
        </div>
        <!-- toHtml escapes all of the text. -->
        <article class="summary text-[15px]">{@html toHtml(parts.email)}</article>
        {#if parts.checks}
          <div class="hint mt-4">
            <Icon name="alert" size={16} />
            <div class="summary"><strong>Check before sending</strong> (not copied){@html toHtml(parts.checks)}</div>
          </div>
        {/if}
      {:else if run.markdown !== undefined}
        <form class="flex max-w-[440px] flex-col gap-3.5" onsubmit={summarize}>
          {#if prompt.about}<p class="mt-1.5 mb-1 text-[15px]">{prompt.about}</p>{/if}
          {@render field('Attendees', 'attendees', 'Names, optional')}
          {#if fields.absent}{@render field(fields.subject ? 'Absent, to copy' : 'Absent', 'absent', 'Names, optional')}{/if}
          {#if fields.subject}{@render field('Subject', 'subject', 'Optional')}{/if}
          <div class="mt-1 flex items-center gap-2">
            <button class="btn btn-primary h-[38px] px-4" disabled={!!problem || transcribing}>Summarize</button>
            <button type="button" class="quiet-btn" onclick={() => edit(prompt)}>Edit prompt</button>
            {#if run.markdown}<button type="button" class="quiet-btn" onclick={() => (run.again = false)}>Cancel</button>{/if}
          </div>
        </form>
      {/if}
    {/if}
  </div>
</div>
