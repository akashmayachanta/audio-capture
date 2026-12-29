<script module lang="ts">
  type Run = { subject: string; attendees: string; absent: string; busy: boolean; error: string; /** undefined = not read yet, null = none */ markdown: string | null | undefined }

  // Per recording, and kept while the window is open: a summary goes on while another
  // recording (or the transcript) is shown.
  const runs = new Map<string, Run>()
  function runOf(id: string): Run {
    let run = runs.get(id)
    if (!run) {
      const fresh: Run = $state({ subject: '', attendees: '', absent: '', busy: false, error: '', markdown: undefined })
      runs.set(id, (run = fresh))
    }
    return run
  }
</script>

<script lang="ts">
  import { local } from '../lib/api'
  import { splitEmail, toHtml, toPasteHtml, toText } from '../lib/summary'
  import Icon from './Icon.svelte'

  /** `problem`: why no summary can be made (no LLM picked); empty = ready. */
  let { id, problem, transcribing }: { id: string; problem: string; transcribing: boolean } = $props()

  const run = $derived(runOf(id))
  const parts = $derived(run.markdown ? splitEmail(run.markdown) : null)
  let copied = $state('')

  $effect(() => {
    const r = run
    copied = ''
    if (r.markdown !== undefined) return
    local
      .summary(id)
      .then((md) => (r.markdown ??= md))
      .catch((e) => (r.error = `Could not read the summary: ${(e as Error).message}`))
  })

  async function summarize(e: Event) {
    e.preventDefault()
    const r = run
    if (r.busy || problem || transcribing) return
    r.busy = true
    r.error = ''
    copied = ''
    try {
      r.markdown = await local.summarize(id, { subject: r.subject, attendees: r.attendees, absent: r.absent })
    } catch (e) {
      r.error = (e as Error).message
    }
    r.busy = false
  }

  /**
   * As HTML too, so the table and the bold text survive in Outlook and Teams. The copy
   * event, not navigator.clipboard: WebView2 refuses that one here.
   */
  function copy(email: string) {
    const put = (e: ClipboardEvent) => {
      e.preventDefault()
      e.clipboardData?.setData('text/html', toPasteHtml(email))
      e.clipboardData?.setData('text/plain', toText(email))
    }
    document.addEventListener('copy', put, { once: true })
    copied = document.execCommand('copy') ? 'Copied' : 'Could not copy'
    document.removeEventListener('copy', put)
    setTimeout(() => (copied = ''), 2500)
  }
</script>

<form class="flex flex-wrap items-end gap-3 rounded-xl border border-line bg-panel p-4 shadow-card" onsubmit={summarize}>
  <label class="flex min-w-[200px] flex-1 flex-col gap-1 text-[12.5px] text-muted"
    >Attendees<input class="input text-[14px] text-fg" bind:value={run.attendees} placeholder="Names, optional" spellcheck="false" autocomplete="off" /></label
  >
  <label class="flex min-w-[160px] flex-1 flex-col gap-1 text-[12.5px] text-muted"
    >Absent, to copy<input class="input text-[14px] text-fg" bind:value={run.absent} placeholder="Names, optional" spellcheck="false" autocomplete="off" /></label
  >
  <label class="flex min-w-[200px] flex-1 flex-col gap-1 text-[12.5px] text-muted"
    >Subject<input class="input text-[14px] text-fg" bind:value={run.subject} placeholder="Optional" autocomplete="off" /></label
  >
  <button class="btn btn-primary" disabled={run.busy || !!problem || transcribing}>{run.busy ? 'Summarizing…' : run.markdown ? 'Summarize again' : 'Summarize'}</button>
</form>

{#if problem}
  <div class="hint mt-3"><Icon name="alert" size={16} /> <span>{problem} <a href="#/settings/services">Open Services</a></span></div>
{/if}
{#if run.error}
  <div class="hint mt-3"><Icon name="alert" size={16} /> <span class="whitespace-pre-wrap">{run.error}</span></div>
{/if}
{#if run.busy}
  <div class="hint hint-neutral mt-3">Waiting for the LLM. Keep this window open.</div>
{/if}

{#if parts}
  <div class="mt-5 mb-2 flex items-center justify-end gap-2">
    {#if copied}<span class="text-[12.5px] text-muted">{copied}</span>{/if}
    <button class="btn btn-sm" onclick={() => copy(parts.email)} title="Paste into Outlook or Teams">Copy email</button>
  </div>
  <!-- toHtml escapes all of the text. -->
  <article class="summary rounded-xl border border-line bg-panel px-6 py-5 shadow-card">{@html toHtml(parts.email)}</article>
  {#if parts.checks}
    <div class="hint mt-3">
      <Icon name="alert" size={16} />
      <div class="summary"><strong>Check before sending</strong> (not copied){@html toHtml(parts.checks)}</div>
    </div>
  {/if}
{/if}
