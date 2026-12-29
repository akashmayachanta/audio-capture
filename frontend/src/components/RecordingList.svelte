<script lang="ts">
  import { fmtDuration, groupByDay } from '../lib/format'
  import { isBusy, progressLabel, type Row } from '../lib/recordings'
  import Icon from './Icon.svelte'

  let {
    rows,
    selected,
    onselect,
    ondelete,
  }: {
    rows: Row[]
    selected: string | null
    onselect: (id: string) => void
    ondelete: (id: string) => void
  } = $props()

  const groups = $derived(groupByDay(rows, new Date()))
  const clock = (r: Row) => r.started.slice(11) || r.file
</script>

{#each groups as g (g.label)}
  <div class="sticky top-0 z-10 bg-panel px-[18px] pt-4 pb-1.5 text-[12.5px] text-muted">{g.label}</div>
  {#each g.items as r (r.id)}
    {@const busy = isBusy(r)}
    <div class={['group relative mx-2 rounded-lg', r.id === selected ? 'bg-sel' : 'hover:bg-panel-2']}>
      <button
        class="flex h-[38px] w-full items-center gap-2.5 rounded-lg px-2.5 text-left tabular-nums -outline-offset-2"
        aria-current={r.id === selected}
        onclick={() => onselect(r.id)}
      >
        <span class="min-w-0 truncate font-semibold">{clock(r)}</span>
        <span class="min-w-0 flex-1 truncate text-muted">{r.apps.join(', ')}</span>
        <span class={['flex flex-none items-center gap-2 text-[13px] text-muted', !busy && 'group-hover:invisible']}>
          {#if busy}
            <svg width="15" height="15" viewBox="0 0 20 20" fill="none" stroke-width="3" role="img" aria-label={r.job!.phase || 'Transcribing'}>
              <circle cx="10" cy="10" r="8" class="stroke-line-strong" />
              <circle cx="10" cy="10" r="8" class="stroke-accent" pathLength="100" stroke-dasharray={`${Math.max(3, r.job!.progress * 100)} 100`} transform="rotate(-90 10 10)" />
            </svg>
          {:else if r.job?.state === 'error'}
            <span class="text-danger" title={`Transcription failed: ${r.job.error}`}><Icon name="alert" size={15} /></span>
          {:else if r.transcribed}
            <span title="Has a transcript"><Icon name="text" size={15} /></span>
          {/if}
          <span class="min-w-12 text-right">{busy ? progressLabel(r.job!) : fmtDuration(r.duration_secs)}</span>
        </span>
      </button>
      <!-- Not while it is being transcribed: the transcriber has the file open. -->
      {#if !busy}
        <button
          class="icon-btn absolute top-1 right-1 size-[30px] opacity-0 group-hover:opacity-100 hover:enabled:text-danger focus-visible:bg-panel-2 focus-visible:opacity-100"
          title="Delete this recording"
          aria-label={`Delete the recording ${r.started || r.file}`}
          onclick={() => ondelete(r.id)}><Icon name="trash" size={16} /></button
        >
      {/if}
    </div>
  {/each}
{/each}
