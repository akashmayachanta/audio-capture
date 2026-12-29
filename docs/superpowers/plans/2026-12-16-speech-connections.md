# Speech Connections Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Servers are set up once on a Services tab, as a list of named connections, and Dictation and Transcription each pick one from a dropdown.

**Architecture:** A new pure module `connections.rs` holds the connection model and turns "service id + connection list" into a route (local / http / ws / claude). `Config` gains `connections`, `transcription.service` and `dictation.service`. The old fields are kept as read-only inputs (`skip_serializing`) that a pure migration turns into connections the first time an old file loads. The frontend gets a pure `lib/connections.ts` (presets, ids, dropdown choices) and a Services tab. The Recordings page loses its engine switch.

**Tech Stack:** Rust (serde, toml, serde_json), Svelte 5 + TypeScript, vitest.

**Spec:** `docs/superpowers/specs/2026-12-16-speech-connections-design.md`

## Global Constraints

- **Leave all changes uncommitted** (CLAUDE.md rule 1). Every task ends with "leave uncommitted", never `git commit`.
- Test first for each logic change (CLAUDE.md rule 2). Keep logic in pure code: `connections.rs`, `config.rs`, `web_api/mod.rs`, `frontend/src/lib/*.ts`.
- `npm run check` stays at 0 errors and 0 warnings.
- Build and test from PowerShell: `cargo test --lib` in `backend/recorder` (set `RC_PATH`, `CMAKE_GENERATOR=Ninja`, `CFLAGS=/FS` first, or use `.\build.ps1 -Test`); `npm test` in `frontend`.
- Old config files load and keep working with no user action.
- Never silently use another server. A missing or broken choice gives an error that names what to fix.
- `/api/speech/settings`, `/api/speech/jobs`, `/api/speech/transcribe`, `/api/speech/cancel` and `/api/speech/test` keep their request and response fields (daily-driver uses them). New fields may be added.
- A blank WebSocket model leaves `model=` out of the URL. A blank key sends no auth headers.
- The service value `"local"` means the transcriber on this PC. A connection id is never `"local"`.
- Copy (exact): tab label `Services`; dropdown option `This PC`; Recordings hint `Set up the service in Settings → Transcription.`

## Review Focus

1. **A connection kind this build doesn't know is saved through the window**, as JSON through `PUT /api/config`. Expected: its kind and extra fields come back unchanged. Test in Task 2 (`unknown_kind_survives_json_and_toml`).
2. **An old config is loaded twice without being saved, or loaded, saved, and loaded again.** Expected: the same connections and services each time, with no duplicates. Test in Task 2 (`migration_is_stable`).
3. **An old config has `[claude] config_dir` set but `engine` isn't `"claude"`.** Expected: the folder isn't lost; a `claude` connection holds it. Test in Task 2.
4. **Two services get the same name, or a name with no letters (`"???"`, `"Local"`).** Expected: the ids are unique, never `local`, never empty. Test in Task 5 (`newId`).
5. **A connection is renamed while Dictation uses it.** Expected: Dictation still uses it, because the id is unchanged. Test in Task 5 (`usedBy` after rename).

---

### Task 1: `connections.rs`: connection model and routing (pure)

**Files:**
- Create: `backend/recorder/src/connections.rs` (tests in its `#[cfg(test)] mod tests`)
- Modify: `backend/recorder/src/lib.rs` (`pub mod connections;`)

**Interfaces:**
- Consumes: `config::SpeechApi` (`sanitized`, `configured`), `config::ClaudeVoice` (`sanitized`).
- Produces:
  ```rust
  pub const LOCAL: &str = "local";
  #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)] #[serde(default)]
  pub struct Connection {
      pub id: String, pub name: String,
      pub kind: String,            // "http" (Default) | "ws" | "claude" | anything else kept as is
      pub base_url: String, pub api_key: String, pub model: String, pub language: String,
      pub config_dir: String,      // claude only
      #[serde(flatten)] pub extra: std::collections::BTreeMap<String, serde_json::Value>,
  }
  #[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum Kind { Http, Ws, Claude, Unknown }
  pub struct Caps { pub recordings: bool, pub dictation: bool }
  impl Kind { pub fn caps(self) -> Caps }
  impl Connection {
      pub fn kind(&self) -> Kind;
      pub fn sanitized(self) -> Self;
      pub fn speech_api(&self) -> SpeechApi;      // base_url, api_key, model, language
      pub fn claude_voice(&self) -> ClaudeVoice;  // config_dir
      pub fn problem(&self) -> Option<String>;    // why it can't be used yet; None = ready
  }
  pub enum DictationRoute { Local, Http(SpeechApi), Ws(SpeechApi), Claude(ClaudeVoice) }
  pub enum RecordingsRoute { Local, Api(Connection) }
  pub fn dictation_route(conns: &[Connection], service: &str) -> Result<DictationRoute, String>;
  pub fn recordings_route(conns: &[Connection], service: &str) -> Result<RecordingsRoute, String>;
  /// The http connection the `/api/speech/*` routes use: `service` when it is http, else the first http one.
  pub fn speech_connection<'a>(conns: &'a [Connection], service: &str) -> Option<&'a Connection>;
  ```

- [ ] **Step 1: Write the failing tests** in `connections.rs`:
  - `kinds_and_caps`: `"http"` → `Kind::Http`, caps both true; `"ws"` and `"claude"` → recordings false, dictation true; `"deepgram"` → `Kind::Unknown`, both false. `Connection::default().kind == "http"`.
  - `sanitized_trims`: `base_url " http://x/v1/ "` → `"http://x/v1"`; `language "Auto"` → `""`; `config_dir "\"C:\\x\\\""` → `"C:\\x"`; `extra` entries with `Value::Null` are dropped.
  - `problem_by_kind`: http with no URL → `Some("Set the address of “A” in Settings → Services.")`; http with a URL and no model → `Some("Set the model name of “A” in Settings → Services.")`; ws with a URL and empty model and key → `None`; claude with an empty `config_dir` → `None`; unknown kind → `Some("“A” needs a newer version of AudCap.")`.
  - `dictation_routes`: `"local"` → `Local`; an http id → `Http(api)` with `api.base_url`; ws → `Ws`; claude → `Claude(v)` with `v.config_dir`; a missing id `"gone"` → `Err("The service “gone” no longer exists. Pick another in Settings → Dictation.")`; a connection with a problem → `Err(that problem)`.
  - `recordings_routes`: `"local"` → `Local`; http → `Api(c)`; ws → `Err("“W” can't transcribe recordings. Pick another in Settings → Transcription.")`; missing → `Err("The service “gone” no longer exists. Pick another in Settings → Transcription.")`.
  - `speech_connection_fallback`: service = an http id → that one; service `"local"` or a ws id → the first http connection; no http → `None`.

- [ ] **Step 2: Run and see them fail.** `cargo test --lib connections::` → compile error (module missing).

- [ ] **Step 3: Implement** `connections.rs` with the interfaces above. `sanitized` reuses `SpeechApi::sanitized` for the four shared fields and `ClaudeVoice::sanitized` for `config_dir`, and lowercases `kind`. Caps: Http `{true,true}`, Ws and Claude `{false,true}`, Unknown `{false,false}`.

- [ ] **Step 4: Run.** `cargo test --lib connections::` → all pass.

- [ ] **Step 5: Leave uncommitted.**

---

### Task 2: Config gets connections + migration from the old format

**Files:**
- Modify: `backend/recorder/src/config.rs` (struct fields, `parse`, `sanitized`, `Default`, tests)
- Create: `backend/recorder/src/config_migrate.rs` (pure `migrate(&mut Config)`, tests in the file); `lib.rs` `mod config_migrate;`

**Interfaces:**
- Consumes: Task 1 `Connection`, `LOCAL`.
- Produces:
  - `Config { ..., pub connections: Vec<Connection>, pub transcription: Transcription }`, `pub struct Transcription { pub service: String }` (default `"local"`), `Dictation { ..., pub service: String }` (default `"local"`).
  - Old fields stay as **read-only inputs**, with `#[serde(skip_serializing)]` and a doc comment "legacy: read by `config_migrate` only": `Config.speech_api`, `Config.claude`, `Dictation.engine`, `server`, `server_url`, `api_key`, `model`. Nothing outside `config_migrate.rs` reads them after Tasks 3 and 4.
  - `pub fn migrate(c: &mut Config)` in `config_migrate.rs`.
  - `Config::parse(text)`: parse `Config`; also parse `text` as `toml::Table`; if the table has neither `connections` nor `transcription`, call `migrate`; then `sanitized()`. `sanitized` maps `Connection::sanitized` over `connections`.

Migration rules (fixed ids and names; `speech_api` = the legacy `[speech_api]`, "has URL" = non-empty after trim):

| Input | Result |
|---|---|
| `speech_api` has a URL | connection `speech-api`, "Speech API", http, its 4 fields; `transcription.service = "speech-api"` |
| no `speech_api` URL | `transcription.service = "local"` |
| `engine = local` | `dictation.service = "local"` |
| `engine = api`, effective server = same, `speech_api` has URL, `dictation.model` empty | `dictation.service = "speech-api"` |
| same as above but `dictation.model` set | extra connection `speech-api-dictation`, "Speech API (dictation)" = `speech-api` with that model; service = it |
| `engine = api` or `ws`, server = custom, `server_url` set | connection `dictation-server`, "Dictation server", kind `http`/`ws`, `server_url`/`api_key`, model = `dictation.model` or `speech_api.model`, language = `speech_api.language`; service = it |
| `engine = ws`, effective server = same, `speech_api` has URL | connection `speech-api-ws`, "Speech API (WebSocket)", ws, the `speech_api` URL/key/language, model = `dictation.model` or `speech_api.model`; service = it |
| server = custom with an empty `server_url` | treated as server = same (spec call 2) |
| no URL anywhere for an `api`/`ws` engine | `dictation.service = "local"` |
| `engine = claude`, or `claude.config_dir` set | connection `claude`, "Claude", kind claude, `config_dir`; if `engine = claude`, `dictation.service = "claude"` |

- [ ] **Step 1: Write the failing tests** in `config_migrate.rs`, one per table row, each parsing a TOML string with `Config::parse` and checking `connections` (ids, kinds, fields) and both services. Plus:
  - `users_config_shape`: `[dictation] engine="api" api_phrases=true server="custom" server_url="" model=""` + `[speech_api] base_url="http://10.10.64.84:82/v1" model="faster-whisper-large-v3" language="en"` → one connection `speech-api`; `dictation.service == "speech-api"`, `transcription.service == "speech-api"`.
  - `migration_is_stable` (Review Focus 2): `parse(old)` twice gives equal configs; `parse(parse(old).to_toml())` equals `parse(old)`; the saved TOML contains no `engine`, `server_url`, `[speech_api]` or `[claude]`.
  - `new_format_is_not_migrated`: a file with `[transcription] service="local"` and a leftover `[speech_api] base_url=...` → `connections` empty.
  - `claude_dir_kept_without_claude_engine` (Review Focus 3).

  In `config.rs` tests:
  - `unknown_kind_survives_json_and_toml` (Review Focus 1): a connection `kind="deepgram"` with extra `region="eu"` → through `serde_json::to_vec` / `from_slice::<Config>` and then `to_toml` / `parse` keeps `kind` and `extra["region"]`.
  - Replace the existing tests that read `speech_api`, `dictation.engine`, `endpoint` and `claude` (`config.rs` around lines 390–550) with equivalents that go through `parse` + migration. Delete `endpoint`/`endpoint_error` tests (Task 3 deletes the methods).
  - `defaults`: `Config::default()` has empty `connections`, both services `"local"`, and its TOML has a `[transcription]` table.

- [ ] **Step 2: Run and see them fail.** `cargo test --lib config` → fail or compile error.

- [ ] **Step 3: Implement** the fields, `migrate`, and the `parse` detection described above.

- [ ] **Step 4: Run.** `cargo test --lib config` → pass. `cargo test --lib` builds (old use sites still compile, because the legacy fields still exist).

- [ ] **Step 5: Leave uncommitted.**

---

### Task 3: Dictation runs on `dictation.service`; WebSocket model optional

**Files:**
- Modify: `backend/recorder/src/dictation/mod.rs` (`api_endpoint`, `uses_api`, `streams_socket`, `refresh_claude_sign_in`, `ensure_server`, `execute` `StartCapture`, the `Done(Ok(0))` fallback, the test near line 1108)
- Modify: `backend/recorder/src/dictation/ws_stt.rs` (`ws_url`, tests)
- Modify: `backend/recorder/src/config.rs` (delete `Dictation::endpoint`, `endpoint_error`)

**Interfaces:**
- Consumes: Task 1 `dictation_route`, `DictationRoute`.
- Produces: `fn route(&self) -> Result<DictationRoute, String>` on `Dictation` (the runtime struct in `dictation/mod.rs`) = `connections::dictation_route(&self.cfg.connections, &self.cfg.dictation.service)`. This is the one place that picks the server.

- [ ] **Step 1: Write the failing test** in `ws_stt.rs`: `ws_url_without_model` — `api("http://10.10.64.23:3050/v1")` with `model = ""` → `Ok("ws://10.10.64.23:3050/v1/audio/transcriptions/ws?language=en")`; with model and language both empty → `"...transcriptions/ws"` (no `?`). Keep the existing test with a model.

- [ ] **Step 2: Run.** `cargo test --lib ws_stt` → fails ("Set the model name.").

- [ ] **Step 3: Implement.**
  - `ws_url`: build the query from the non-empty `model` and `language` parts only.
  - In `dictation/mod.rs`, replace every engine check with a match on `self.route()`:
    - `uses_api` → `Ok(Http(_))`; `streams_socket` → `Ok(Ws(_) | Claude(_))`; `api_endpoint` → the `SpeechApi` inside `Http`/`Ws`.
    - `StartCapture`: on `Err(e)`, push `Input::CaptureFailed(e)` and return. This replaces the `endpoint_error` check and covers every kind.
    - `Ws(api)` → `ws_stt::open(&api)`; `Claude(v)` → `claude_auth::resolve_dir(&v)`.
    - `refresh_claude_sign_in`: poke only on `Ok(Claude(v))`. `ensure_server`: start the transcriber only on `Ok(Local)`.
  - Delete `Dictation::endpoint` and `endpoint_error` from `config.rs`. Fix the test near `mod.rs:1108` to build its `SpeechApi` directly.

- [ ] **Step 4: Run.** `cargo test --lib` → all pass. Running `grep -n "speech_api\|\.engine\|cfg.claude" backend/recorder/src/dictation/` finds no matches.

- [ ] **Step 5: Leave uncommitted.**

---

### Task 4: Web API reads connections

**Files:**
- Modify: `backend/recorder/src/web_api/mod.rs` (`speech/settings`, `speech/test`, `speech/jobs`, `speech/transcribe`; delete `dictation/test`; tests near lines 700–830)

**Interfaces:**
- Consumes: Task 1 `speech_connection`, `recordings_route`, `Connection::{kind, speech_api, claude_voice, problem}`; `speech_api::test`, `ws_stt::test`, `claude_stt::test`, `claude_auth::resolve_dir`.
- Produces (HTTP):
  - `GET /api/speech/settings` → `{base_url, api_key, model, language, configured}` from `speech_connection(&c.connections, &c.transcription.service)`. With none, `SpeechApi::default()` values and `configured:false`.
  - `PUT /api/speech/settings` body `SpeechApi` → updates that connection's 4 fields, or appends `{id:"speech-api" (or "speech-api-2", ...), name:"Speech API", kind:"http"}` when there is none. Never changes `transcription.service` or `dictation.service`. Same response as GET.
  - `POST /api/speech/test` body `Connection` (missing `kind` = http) → `{ok, message, latency_ms, text}`. http → `speech_api::test` (`text = "{message} ({latency_ms} ms)"` when ok, else `message`); ws → `ws_stt::test`; claude → `claude_stt::test(&resolve_dir(&c.claude_voice()))`; for ws and claude, `message = text` and `latency_ms = 0`. Unknown kind → `ok:false` with the `problem()` text.
  - `GET /api/speech/jobs` → today's `{jobs, configured, model}`, where `configured`/`model` come from `speech_connection`, **plus** `uses: "local"|"api"`, `name`, `problem`, all from `recordings_route(&c.connections, &c.transcription.service)`: Ok(Local) → `"local"`, `""`, `""`; Ok(Api(conn)) → `"api"`, `conn.name`, `conn.problem()` or `""`; Err(e) → `"api"`, `""`, `e`.
  - `POST /api/speech/transcribe` → submits with `speech_connection(...).speech_api()`. With none → 409 `"No speech server is set up. Add one in Settings → Services."`.
  - `POST /api/dictation/test` is removed (the Dictation tab tests through `/api/speech/test`).

- [ ] **Step 1: Write the failing tests** (FakeHost with a temp config, as the existing tests do):
  - `speech_settings_get_uses_transcription_connection`: two http connections, `transcription.service` = the second → GET returns the second's URL. With `service="local"` → the first.
  - `speech_settings_put_updates_in_place_and_keeps_services`: PUT a new model → that connection changed; `transcription.service` and `dictation.service` unchanged; no connection added.
  - `speech_settings_put_creates_when_none`: no connections → PUT adds `speech-api` (kind http); services stay `"local"`.
  - `speech_test_without_kind_is_http`: body `{"base_url":"","model":""}` → `ok:false`, message `"Fill in the base URL and the model name."`, and `text` present.
  - `speech_jobs_reports_uses`: `service="local"` → `uses:"local"`; an http id → `uses:"api"`, `name`; a ws id → `uses:"api"`, `problem` = the "can't transcribe recordings" text.
  - `dictation_test_route_is_gone`: `POST /api/dictation/test` → 404.
  - Update the existing tests that set `speech_api` / `dictation.engine` (around lines 730 and 775) to set `connections` and services instead.

- [ ] **Step 2: Run and see them fail.** `cargo test --lib web_api` → fail.

- [ ] **Step 3: Implement** the routes above.

- [ ] **Step 4: Run.** `cargo test --lib` → all pass. Running `grep -rn "\.speech_api\b\|\.claude\b\|dictation\.engine" backend/recorder/src --include=*.rs` finds matches only in `config.rs` and `config_migrate.rs`.

- [ ] **Step 5: Leave uncommitted.**

---

### Task 5: Frontend model: types, `lib/connections.ts`, tabs

**Files:**
- Modify: `frontend/src/lib/api.ts` (types, `speechTest`, `speechJobs`; delete `testDictation`, `DictationEngine`, `DictationServer`)
- Create: `frontend/src/lib/connections.ts`, `frontend/src/lib/connections.test.ts`
- Modify: `frontend/src/lib/settingsTabs.ts`, `settingsTabs.test.ts`, `frontend/src/lib/config.test.ts` (fixture fields)
- Delete: `frontend/src/lib/dictation.ts`, `dictation.test.ts`, `engine.ts`, `engine.test.ts`

**Interfaces:**
- Consumes: the HTTP shapes from Task 4.
- Produces:
  ```ts
  // api.ts
  export type Connection = { id: string; name: string; kind: string; base_url: string; api_key: string; model: string; language: string; config_dir: string; [extra: string]: unknown }
  // Config: + connections: Connection[]; transcription: { service: string }; dictation.service: string
  //         − speech_api; − dictation.{engine, server, server_url, api_key, model}
  local.speechTest(c: Connection): Promise<{ ok: boolean; message: string; latency_ms: number; text: string }>
  local.speechJobs(): Promise<{ jobs: Job[]; configured: boolean; model: string; uses: 'local' | 'api'; name: string; problem: string }>
  // connections.ts
  export const LOCAL = 'local'
  export type Feature = 'dictation' | 'recordings'
  export const KINDS: Record<'http' | 'ws' | 'claude', { label: string; recordings: boolean; dictation: boolean }>
  // labels: 'HTTP', 'WebSocket', 'Claude'
  export type Preset = { key: 'groq' | 'openai' | 'office-ws' | 'claude' | 'http'; label: string; make: () => Omit<Connection, 'id'> }
  export const PRESETS: Preset[]
  export function newId(name: string, taken: string[]): string
  export function addService(list: Connection[], preset: Preset): Connection[]   // unique name: "Groq", "Groq 2"
  export function duplicateService(list: Connection[], id: string): Connection[] // "<name> copy", new id
  export function choices(list: Connection[], feature: Feature, current: string): { value: string; label: string }[]
  export function usedBy(cfg: Pick<Config, 'dictation' | 'transcription'>, id: string): ('Dictation' | 'Transcription')[]
  export function problem(c: Connection): string | null   // the same texts as Rust Connection::problem
  ```
  Preset values (label → name, kind, base_url, model, language):
  - `Groq` → "Groq", http, `https://api.groq.com/openai/v1`, `whisper-large-v3-turbo`, `en`
  - `OpenAI` → "OpenAI", http, `https://api.openai.com/v1`, `whisper-1`, `en`
  - `Office speech service (WebSocket)` → "Office speech service", ws, `""`, `""`, `en`
  - `Claude` → "Claude", claude, all URL fields `""`, `config_dir ""`
  - `Other OpenAI-compatible server` → "Speech server", http, `""`, `faster-whisper-large-v3`, `en`

- [ ] **Step 1: Write the failing tests** in `connections.test.ts`:
  - `newId` (Review Focus 4): `('Whisper Max', [])` → `'whisper-max'`; `('Groq', ['groq'])` → `'groq-2'`; `('Groq', ['groq','groq-2'])` → `'groq-3'`; `('???', [])` → `'service'`; `('Local', [])` → `'local-2'`.
  - `addService`: adding Groq twice → names `Groq`, `Groq 2`; ids `groq`, `groq-2`; fields from the preset.
  - `duplicateService`: copies every field (including unknown extra keys), with name `"<name> copy"` and a new id.
  - `choices`: the first entry is `{value:'local', label:'This PC'}`. For `'recordings'`, ws and claude are filtered out. Labels are `"<name> (<kind label>)"`. A `current` id not in the list adds `{value: current, label: 'Deleted service'}`. Unknown kinds are left out.
  - `usedBy` (Review Focus 5): a dictation on `'a'` → `['Dictation']`; after renaming `a`, it is still `['Dictation']`; both → `['Dictation','Transcription']`.
  - `problem`: the same cases as Rust `problem_by_kind`.

  In `settingsTabs.test.ts`: `TABS` ids are `['recording','dictation','transcription','services']`. Editing `connections` marks `services`; editing `transcription` marks `transcription`. Replace the stale Claude-folder test with these.

- [ ] **Step 2: Run.** `npm test` in `frontend` → fail.

- [ ] **Step 3: Implement** `connections.ts`, the `api.ts` types, and `settingsTabs` (`TAB_OF` += `connections: 'services', transcription: 'transcription'`; delete `speech_api`). Delete `dictation.ts`, `engine.ts` and their tests.

- [ ] **Step 4: Run.** `npm test` → pass. `npm run check` → errors only in `Settings.svelte` / `Recordings.svelte` (fixed in Tasks 6–8).

- [ ] **Step 5: Leave uncommitted.**

---

### Task 6: Services tab

**Files:**
- Create: `frontend/src/components/ServiceCard.svelte`
- Modify: `frontend/src/routes/Settings.svelte` (Services tab section; remove the Speech API card and `testSpeech` / `speechTest` state)

**Interfaces:**
- Consumes: Task 5 `PRESETS`, `addService`, `duplicateService`, `usedBy`, `KINDS`, `local.speechTest`.
- Produces: `ServiceCard.svelte` props `{ connection: Connection ($bindable), usedBy: string[], ondelete: () => void, onduplicate: () => void }`.

- [ ] **Step 1: Build the card.** The header shows the name, a kind badge (`KINDS[kind].label`, or "Newer version" for unknown kinds), "Used by: …" when it is used, Test, and Duplicate/Delete. Delete is disabled with `title="In use by Dictation"` (or Transcription) while it is used.
  - http and ws: Name, Address (placeholder `http://10.10.64.84:82/v1`), API key (password + Show), Model (datalist `SPEECH_MODELS`, placeholder `optional: server default` for ws), Language (`speechLanguages`).
  - claude: Name, and "Claude Code folder" (placeholder `%USERPROFILE%\.claude`, help "Empty = the default sign-in.").
  - unknown kind: read-only text "Made by a newer version of AudCap. Kept as is."
  - Test → `local.speechTest($state.snapshot(connection))`. The result line shows `text`, colored by `ok`.
- [ ] **Step 2: Add the Services tab section** in `Settings.svelte`: intro line "Servers that turn speech into text. Dictation and Transcription each pick one.", a card per connection, then a `<select>` whose first option is "+ Add service…" and then one option per `PRESETS` label. Choosing one calls `addService` and resets the select. With no connections, show "No services yet. Add one below; until then everything runs on this PC."
- [ ] **Step 3: Verify.** `npm run check` → no errors in `ServiceCard.svelte`.
- [ ] **Step 4: Leave uncommitted.**

---

### Task 7: Dictation and Transcription tabs pick a service

**Files:**
- Modify: `frontend/src/routes/Settings.svelte`

**Interfaces:**
- Consumes: Task 5 `choices`, `problem`, `LOCAL`; `local.speechTest`.

- [ ] **Step 1: Dictation tab.** Remove "Transcribe with", "Dictation server", "Server URL", "API key", "Model", their Test row, `DICTATION_ENGINES`, `DICTATION_SERVERS`, `testDictation` and the `dictation.ts` imports. Add, after the key fields and the shortcut:
  - Field "Service" (help: "Where your speech is turned into text. Set servers up on the Services tab."): `<select bind:value={form.dictation.service}>` over `choices(form.connections, 'dictation', form.dictation.service)`, then a link `Manage services` to `#/settings/services`, then a Test button, hidden for `local`, that tests the selected connection. When the selected connection has a `problem(...)`, show it under the field.
  - Selected kind http: Toggle "Send each phrase while I talk" (`api_phrases`).
  - Service `local`: "Paste the text" (`paste_mode`) as today.
  - The bottom hint: local → today's transcriber text; otherwise "Dictation uses “<name>”."
- [ ] **Step 2: Transcription tab.** Card "Recordings" with Field "Service" (help "Used when you click Transcribe on the Recordings page."): a select over `choices(form.connections, 'recordings', form.transcription.service)` + `Manage services` link + the `problem` line. The transcriber card stays below it, unchanged.
- [ ] **Step 3: Verify.** `npm run check` → 0 errors and 0 warnings in `Settings.svelte`. `npm test` → pass.
- [ ] **Step 4: Leave uncommitted.**

---

### Task 8: Recordings page follows Settings

**Files:**
- Modify: `frontend/src/routes/Recordings.svelte`

**Interfaces:**
- Consumes: Task 4/5 `speechJobs()` → `uses`, `name`, `problem`.

- [ ] **Step 1: Implement.** Remove the `Segmented` "Transcribe with" block, the `engine.ts` import, `chosen` and `chooseEngine`. Add `let uses = $state<'local' | 'api' | null>(null)` and `apiProblem`, both set in `pollSpeech`.
  - Use `uses === 'api'` wherever the page now reads `engine === 'api'`. While `uses === null`, show no hints and disable Transcribe.
  - `uses === 'api'` with `apiProblem` or `!apiConfigured` → `hint`: "Set up the service in Settings → Transcription." The text links to `#/settings/transcription`, and `apiProblem` is shown under it when set.
  - `uses === 'local'` → today's offline / folder / model hints.
- [ ] **Step 2: Verify.** `npm run check` → 0 errors, 0 warnings. `npm test` → pass.
- [ ] **Step 3: Leave uncommitted.**

---

### Task 9: Docs and full verification

**Files:**
- Modify: `docs/architecture.md` (config section: `[[connections]]`, `[transcription]`, `dictation.service`, migration, `connections.rs`, `config_migrate.rs`, Settings tabs, Recordings without the switch, the `/api/speech/*` fields, `dictation/test` removed); `README.md` (the settings user docs)

- [ ] **Step 1: Update both docs** to describe the new tabs and config. Remove mentions of `[speech_api]`, `[claude]`, `engine`, `server_url`, and the Recordings "Transcribe with" switch (except as "old files are converted").
- [ ] **Step 2: Run everything.** `.\build.ps1 -Test` → all Rust and frontend tests pass. `npm run check` → `0 ERRORS 0 WARNINGS`. `.\build.ps1 -Dev` → the debug exe builds.
- [ ] **Step 3: Check the migration on a copy of the real config,** without touching it. Copy `%APPDATA%\AudCap\config.toml` to the scratchpad. Add an `#[ignore]` test `migrate_file_from_env` that parses the file named by `AUDCAP_MIGRATE_CHECK` and prints `connections` with keys masked. Run `cargo test --lib migrate_file_from_env -- --ignored --nocapture`. Expected: one connection `speech-api` at `http://10.10.64.84:82/v1`; dictation and transcription both use it.
- [ ] **Step 4: Leave uncommitted.** Report to the user: what changed, and that the window needs a manual look (Services, Dictation, Transcription tabs and Recordings). Do not start a second tray.
