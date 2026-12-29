<script lang="ts">
  import Card from './Card.svelte'
  import Field from './Field.svelte'
  import Toggle from './Toggle.svelte'
  import { local, type Connection } from '../lib/api'
  import { kindOf } from '../lib/connections'
  import { SPEECH_MODELS, speechLanguages } from '../lib/speech'

  // One service on the Services tab.
  let {
    connection = $bindable(),
    usedBy,
    ondelete,
    onduplicate,
  }: { connection: Connection; usedBy: string[]; ondelete: () => void; onduplicate: () => void } = $props()

  const kind = $derived(kindOf(connection))
  const llm = $derived(connection.kind === 'llm')
  let showKey = $state(false)
  let testing = $state(false)
  let result = $state<{ ok: boolean; text: string } | null>(null)
  let picking = $state(false)

  async function test() {
    testing = true
    result = null
    try {
      const r = await local.speechTest($state.snapshot(connection) as Connection)
      result = { ok: r.ok, text: r.text }
    } catch (e) {
      result = { ok: false, text: (e as Error).message }
    } finally {
      testing = false
    }
  }

  async function browse() {
    picking = true
    try {
      const r = await local.pickFolder()
      if (r.path) connection.config_dir = r.path
    } catch (e) {
      result = { ok: false, text: `Could not open the folder picker: ${(e as Error).message}` }
    }
    picking = false
  }

  const description = $derived(
    [kind ? kind.label : 'Newer version', usedBy.length ? `Used by ${usedBy.join(' and ')}` : 'Not used'].join(' · '),
  )
</script>

<Card title={connection.name || 'Unnamed service'} {description}>
  {#snippet aside()}
    <div class="flex items-center gap-1.5">
      {#if kind}<button class="btn btn-sm" onclick={test} disabled={testing}>{testing ? 'Testing…' : 'Test'}</button>{/if}
      <button class="btn btn-sm" onclick={onduplicate}>Duplicate</button>
      <button
        class="btn btn-sm"
        onclick={ondelete}
        disabled={usedBy.length > 0}
        title={usedBy.length ? `In use by ${usedBy.join(' and ')}. Pick another service there first.` : undefined}>Delete</button
      >
    </div>
  {/snippet}
  {#if !kind}
    <p class="m-0 text-[13px] text-muted">Made by a newer version of AudCap. Kept as is.</p>
  {:else}
    <Field label="Name">
      <input class="input w-full max-w-[320px]" bind:value={connection.name} spellcheck="false" autocomplete="off" />
    </Field>
    {#if connection.kind === 'claude'}
      <Field label="Claude Code folder" help="Uses the Claude sign-in in this folder. Empty = the default sign-in.">
        <input class="input min-w-[260px] flex-1" bind:value={connection.config_dir} placeholder="%USERPROFILE%\.claude" spellcheck="false" autocomplete="off" />
        <button class="btn" onclick={browse} disabled={picking}>Browse…</button>
      </Field>
    {:else}
      <Field label="Address" help={connection.kind === 'ws' ? 'ws:// or wss://, up to and including /v1.' : 'Up to and including /v1.'}>
        <input
          class="input min-w-[260px] flex-1"
          bind:value={connection.base_url}
          placeholder={connection.kind === 'ws' ? 'ws://10.10.64.23:3050/v1' : llm ? 'https://api.openai.com/v1' : 'http://10.10.64.84:82/v1'}
          spellcheck="false"
          autocomplete="off"
        />
      </Field>
      <Field label="API key" help="Optional. Leave blank if the server needs none.">
        <input class="input min-w-[260px] flex-1" type={showKey ? 'text' : 'password'} bind:value={connection.api_key} spellcheck="false" autocomplete="off" />
        <button class="btn btn-sm" onclick={() => (showKey = !showKey)}>{showKey ? 'Hide' : 'Show'}</button>
      </Field>
      <Field label="Model" help={connection.kind === 'ws' ? 'Optional. Empty = the server’s default model.' : llm ? 'The chat model that writes the summaries.' : 'Pick one or type any model the server has.'}>
        <input
          class="input w-full max-w-[320px]"
          list={llm ? undefined : `service-models-${connection.id}`}
          bind:value={connection.model}
          placeholder={connection.kind === 'ws' ? 'server default' : llm ? 'model name' : 'whisper-1'}
          spellcheck="false"
          autocomplete="off"
        />
        <datalist id={`service-models-${connection.id}`}>
          {#each SPEECH_MODELS as m (m)}<option value={m}></option>{/each}
        </datalist>
      </Field>
      {#if llm}
        <Field label="Thinking" help="For models that can think first, such as Qwen on Ollama. Off is faster. Some servers refuse On or Off; then use Server default.">
          <select class="input w-56" bind:value={connection.thinking}>
            <option value="">Server default</option>
            <option value="on">On</option>
            <option value="off">Off</option>
          </select>
        </Field>
        <Field label="Stream" help="Show a summary while it is being written.">
          <Toggle label="Stream" hideLabel bind:checked={connection.stream} />
        </Field>
      {:else}
        <Field label="Language" help="Auto-detect lets the server guess.">
          <select class="input w-56" bind:value={connection.language}>
            {#each speechLanguages(connection.language) as [code, name] (code)}<option value={code}>{name}</option>{/each}
          </select>
        </Field>
      {/if}
    {/if}
    {#if result}
      <span class={['text-[13px]', result.ok ? 'text-ok' : 'text-danger']}>{result.text}</span>
    {/if}
  {/if}
</Card>
