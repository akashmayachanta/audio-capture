<script lang="ts">
  import { canSave, type Draft } from '../lib/prompts'
  import { toHtml } from '../lib/summary'
  import Segmented from './Segmented.svelte'

  let {
    draft = $bindable(),
    undo,
    busy,
    onsave,
    oncancel,
    onundo,
  }: {
    draft: Draft
    /** The label of the button on the right (Reset, Delete); empty = none. */
    undo: string
    busy: boolean
    onsave: () => void
    oncancel: () => void
    onundo: () => void
  } = $props()

  const VIEWS: { value: 'preview' | 'edit'; label: string }[] = [
    { value: 'preview', label: 'Preview' },
    { value: 'edit', label: 'Edit' },
  ]
  // A new prompt has nothing to preview.
  let view = $state<'preview' | 'edit'>(draft.text ? 'preview' : 'edit')
</script>

<form class="flex flex-col gap-3.5" onsubmit={(e) => (e.preventDefault(), canSave(draft) && onsave())}>
  <label class="flex flex-col gap-1.5 text-muted">Name<input class="input text-fg" bind:value={draft.name} maxlength="60" autocomplete="off" /></label>
  <div class="flex flex-col gap-1.5">
    <div class="flex items-center justify-between gap-3 text-muted">
      <span>What the summary should contain</span>
      <Segmented label="View" bind:value={view} options={VIEWS} small />
    </div>
    {#if view === 'edit'}
      <textarea
        class="input h-[320px] resize-y py-2 font-mono text-[13px] leading-[1.55] text-fg"
        aria-label="What the summary should contain, in Markdown"
        bind:value={draft.text}
        placeholder="Say who it is for, which sections it needs and how long it may be."
      ></textarea>
    {:else}
      <!-- toHtml escapes all of the text. -->
      <article class="summary h-[320px] overflow-y-auto rounded-lg border border-line px-3 py-2 text-[15px]">{@html toHtml(draft.text)}</article>
    {/if}
  </div>
  <p class="text-[13px] text-muted">The shared rules in base.md, in the prompt folder, are added to every prompt.</p>
  <div class="flex flex-wrap items-center gap-2">
    <button class="btn btn-primary h-[38px] px-4" disabled={busy || !canSave(draft)}>Save prompt</button>
    <button type="button" class="quiet-btn" disabled={busy} onclick={oncancel}>Cancel</button>
    {#if undo}<button type="button" class="quiet-btn ml-auto" disabled={busy} onclick={onundo}>{undo}</button>{/if}
  </div>
</form>
