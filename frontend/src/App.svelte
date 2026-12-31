<script lang="ts">
  import { onMount } from 'svelte'
  import Recordings from './routes/Recordings.svelte'
  import Settings from './routes/Settings.svelte'
  import { applyTheme, loadTheme, saveTheme } from './lib/theme'

  type Route = 'recordings' | 'settings'
  const routeOf = (): Route => (location.hash.startsWith('#/settings') ? 'settings' : 'recordings')
  let route = $state<Route>(routeOf())

  // Changed in Settings → General.
  let theme = $state(loadTheme())
  $effect(() => {
    saveTheme(theme)
    return applyTheme(theme)
  })

  onMount(() => {
    const onHash = () => (route = routeOf())
    window.addEventListener('hashchange', onHash)
    return () => window.removeEventListener('hashchange', onHash)
  })
</script>

<!-- Both pages stay mounted: unsaved settings and the player survive switching. -->
<main class="relative h-full min-h-0">
  <div class={['absolute inset-0', route !== 'recordings' && 'hidden']}><Recordings active={route === 'recordings'} /></div>
  <div class={['absolute inset-0', route !== 'settings' && 'hidden']}><Settings active={route === 'settings'} bind:theme /></div>
</main>
