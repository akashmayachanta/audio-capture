<script lang="ts" module>
  export type MenuItem = { label: string; onclick: () => void; disabled?: boolean; title?: string; danger?: boolean }
</script>

<script lang="ts">
  // The “⋯” button and its list of actions. Closes on a choice, Escape or a click elsewhere.
  import Icon from './Icon.svelte'

  let { label, items }: { label: string; items: MenuItem[] } = $props()

  let open = $state(false)
  let root: HTMLElement
  let button: HTMLButtonElement

  function choose(item: MenuItem) {
    open = false
    button.focus()
    item.onclick()
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key !== 'Escape' || !open) return
    open = false
    button.focus()
  }
</script>

<svelte:window onpointerdown={(e) => open && !root.contains(e.target as Node) && (open = false)} {onkeydown} />

<div class="relative -mr-2.5 flex-none" bind:this={root}>
  <button bind:this={button} class="icon-btn size-10" title={label} aria-label={label} aria-expanded={open} onclick={() => (open = !open)}>
    <Icon name="dots" size={20} filled />
  </button>
  {#if open}
    <div class="absolute top-11 right-0 z-30 flex w-[210px] flex-col rounded-xl border border-line-strong bg-raised p-1.5 shadow-lg">
      {#each items as item (item.label)}
        {#if item.danger}<div class="mx-1 my-1.5 h-px bg-line"></div>{/if}
        <button
          class={['h-9 rounded-lg px-2.5 text-left hover:enabled:bg-panel-2 disabled:opacity-45', item.danger && 'text-danger']}
          title={item.title}
          disabled={item.disabled}
          onclick={() => choose(item)}>{item.label}</button
        >
      {/each}
    </div>
  {/if}
</div>
