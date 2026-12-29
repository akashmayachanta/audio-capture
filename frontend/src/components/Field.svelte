<script lang="ts">
  import type { Snippet } from 'svelte'

  // One settings row: label (and help) on the left, the control on the right.
  // `stack` puts a wide control (a path, a list of chips) under the label instead.
  let { label, help = '', stack = false, children }: { label: string; help?: string; stack?: boolean; children: Snippet } = $props()
</script>

<div class={['flex gap-x-6 gap-y-2.5', stack ? 'flex-col' : 'flex-wrap items-center justify-between']}>
  <div class={['min-w-0', !stack && 'flex-1 basis-[220px]']}>
    <div class="font-medium">{label}</div>
    {#if help}<div class="mt-0.5 text-[12.5px] leading-snug text-muted">{help}</div>{/if}
  </div>
  <div class={['flex min-w-0 flex-wrap items-center gap-2', !stack && 'justify-end']}>
    {@render children()}
  </div>
</div>
