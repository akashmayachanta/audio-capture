<script lang="ts">
  // Picks the part of a recording to keep: Start and End from the player's position,
  // for both speakers (the file is cut) or one (their audio outside is muted).
  import { fmtTime } from '../lib/format'
  import { canSave, confirmText, fullRange, setEnd, setStart, trimSummary, type TrimRange, type TrimTarget } from '../lib/trim'
  import Segmented from './Segmented.svelte'

  let {
    total,
    time,
    speakers,
    busy = false,
    range = $bindable(),
    target = $bindable('both'),
    onsave,
    oncancel,
    onseek,
  }: {
    total: number
    time: number
    speakers: string[]
    busy?: boolean
    range?: TrimRange
    target?: TrimTarget
    onsave: (r: TrimRange, target: TrimTarget) => void
    oncancel: () => void
    onseek: (t: number) => void
  } = $props()

  // The bar opens on a loaded recording; its length doesn't change while it is open.
  // svelte-ignore state_referenced_locally
  if (!range) range = fullRange(total)
  const r = $derived(range ?? fullRange(total))

  function save() {
    if (!confirm(confirmText(r, target))) return
    onsave(r, target)
  }
</script>

<div class="mt-2 flex flex-wrap items-center gap-x-5 gap-y-2.5 rounded-2xl border border-line bg-panel px-3.5 py-3 text-[13px] shadow-card">
  {#if speakers.length > 1}
    <Segmented
      small
      label="Trim"
      bind:value={target}
      options={[
        { value: 'both', label: 'Both' },
        { value: 'me', label: 'Me' },
        { value: 'others', label: 'Others' },
      ]}
    />
  {/if}
  {#each [{ label: 'Start', at: r.start, set: () => (range = setStart(r, time, total)) }, { label: 'End', at: r.end, set: () => (range = setEnd(r, time, total)) }] as h (h.label)}
    <div class="flex items-center gap-2">
      <span class="text-muted">{h.label}</span>
      <button class="tabular-nums text-accent hover:underline" title="Go there" onclick={() => onseek(h.at)}>{fmtTime(h.at)}</button>
      <button class="btn btn-sm" onclick={h.set} disabled={busy}>Set to {fmtTime(time)}</button>
    </div>
  {/each}
  <span class="tabular-nums text-muted">{trimSummary(r, total, target)}</span>
  <div class="ml-auto flex gap-2">
    <button class="btn btn-sm" onclick={oncancel} disabled={busy}>Cancel</button>
    <button class="btn btn-sm btn-primary" onclick={save} disabled={busy || !canSave(r, total)}>{busy ? 'Trimming…' : 'Save trim'}</button>
  </div>
</div>
