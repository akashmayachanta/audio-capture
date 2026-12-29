<script module lang="ts">
  import type { Draft, Prompt } from '../lib/prompts'

  // Kept while the window is open, so an unsaved edit survives a look at another tab.
  const editor: { draft: Draft | null; /** the prompt it was opened from */ from: Prompt | null } = $state({ draft: null, from: null })
</script>

<script lang="ts">
  import { onMount } from 'svelte'
  import { local } from '../lib/api'
  import { changed, draftOf, NEW_DRAFT } from '../lib/prompts'
  import Card from './Card.svelte'
  import Icon from './Icon.svelte'
  import PromptEditor from './PromptEditor.svelte'

  let prompts = $state<Prompt[]>([])
  let error = $state('')
  let busy = $state(false)

  async function load() {
    try {
      prompts = await local.prompts('')
      error = ''
    } catch (e) {
      error = `Could not read the prompts: ${(e as Error).message}`
    }
  }

  // Again on focus: the files may have been edited in the folder.
  onMount(() => {
    void load()
    window.addEventListener('focus', load)
    return () => window.removeEventListener('focus', load)
  })

  /** Asks before an edit is lost. */
  function close(): boolean {
    if (editor.draft && changed(editor.draft, editor.from) && !confirm('Discard your changes to this prompt?')) return false
    editor.draft = null
    return true
  }

  function edit(p: Prompt | null) {
    if (!close()) return
    editor.from = p
    editor.draft = p ? draftOf(p) : { ...NEW_DRAFT }
  }

  async function change(f: () => Promise<unknown>) {
    busy = true
    error = ''
    try {
      await f()
      editor.draft = null
      await load()
    } catch (e) {
      error = (e as Error).message
    }
    busy = false
  }

  function remove(p: Prompt) {
    if (confirm(`Delete the prompt “${p.name}”?`)) void change(() => local.deletePrompt(p.id))
  }

  function reset(p: Prompt) {
    if (confirm(`Reset “${p.name}” to how it came with AudCap?`)) void change(() => local.resetPrompt(p.id))
  }
</script>

<Card title="Prompts" description="One .md file each. Changes apply to the next summary.">
  {#if error}
    <div class="hint"><Icon name="alert" size={16} /> <span>{error}</span></div>
  {/if}
  {#if editor.draft}
    <PromptEditor
      bind:draft={editor.draft}
      undo={editor.from?.edited ? 'Reset to original' : ''}
      {busy}
      onsave={() => change(() => local.savePrompt(editor.draft!))}
      oncancel={close}
      onundo={() => reset(editor.from!)}
    />
  {:else}
    {#each prompts as p (p.id)}
      <div class="flex items-center gap-2">
        <span class="min-w-0 flex-1 break-words">{p.name}</span>
        <button type="button" class="quiet-btn" disabled={busy} onclick={() => edit(p)}>Open</button>
        <button type="button" class="quiet-btn" disabled={busy} onclick={() => remove(p)}>Delete</button>
      </div>
    {/each}
    <div class="flex flex-wrap gap-2">
      <button type="button" class="btn" onclick={() => edit(null)}>New prompt</button>
      <button type="button" class="btn" onclick={() => local.openPromptFolder().catch((e) => (error = (e as Error).message))}><Icon name="folder" size={16} /> Open folder</button>
    </div>
  {/if}
</Card>
