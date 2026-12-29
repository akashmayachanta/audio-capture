<script lang="ts">
  import { canSave, type Draft } from '../lib/prompts'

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
</script>

<form class="flex flex-col gap-3.5" onsubmit={(e) => (e.preventDefault(), canSave(draft) && onsave())}>
  <label class="flex flex-col gap-1.5 text-muted">Name<input class="input text-fg" bind:value={draft.name} maxlength="60" autocomplete="off" /></label>
  <label class="flex flex-col gap-1.5 text-muted"
    >What the summary should contain<textarea
      class="input h-[320px] resize-y py-2 leading-[1.55] text-fg"
      bind:value={draft.text}
      placeholder="Say who it is for, which sections it needs and how long it may be."
    ></textarea></label
  >
  <p class="text-[13px] text-muted">AudCap always adds the basics: who Me and Others are, use only what was said, and list anything to check.</p>
  <div class="flex flex-wrap items-center gap-2">
    <button class="btn btn-primary h-[38px] px-4" disabled={busy || !canSave(draft)}>Save prompt</button>
    <button type="button" class="quiet-btn" disabled={busy} onclick={oncancel}>Cancel</button>
    {#if undo}<button type="button" class="quiet-btn ml-auto" disabled={busy} onclick={onundo}>{undo}</button>{/if}
  </div>
</form>
