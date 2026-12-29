<script lang="ts">
  import type { Snippet } from 'svelte'

  // A settings group: a heading above a rounded panel of rows, one divider between rows.
  // Every direct child of the panel is a row and gets the same padding (Field, a hint, a note).
  let { title = '', description = '', children, aside }: { title?: string; description?: string; children: Snippet; aside?: Snippet } = $props()
</script>

<section class="flex flex-col gap-2">
  {#if title || aside}
    <header class="flex items-end justify-between gap-4 px-1">
      <div class="min-w-0">
        {#if title}<h3 class="m-0 text-[13px] font-semibold text-fg">{title}</h3>{/if}
        {#if description}<p class="mt-0.5 text-[12.5px] text-muted">{description}</p>{/if}
      </div>
      {@render aside?.()}
    </header>
  {/if}
  <div class="divide-y divide-line overflow-hidden rounded-xl border border-line bg-panel shadow-card [&>*]:px-4 [&>*]:py-3.5">
    {@render children()}
  </div>
</section>
