# Speech connections: set up servers once, pick one per feature

Date: 2026-12-16. Status: draft for review.

## Why

Settings asks for the same server in three places, with three different words for it:

- Transcription tab, **Speech API** card: an HTTP server (URL, key, model, language).
- Dictation tab, **Transcribe with** (Transcriber / Speech API / WebSocket) mixes *which server*
  with *how to talk to it*.
- Dictation tab, **Dictation server** (Same as Speech API / Custom) + **Model** override is a
  second way to choose the server, shown only for two of the three engines.
- Recordings page, **Transcribe with** (kept in the window's localStorage) is a third choice
  that Settings never shows. It is removed.

The user could not tell which server dictation or recordings were using. Their saved config
had `server = "custom"` with an empty URL, so every dictation failed.

The user also wants to add more providers later (Groq first), so adding one must be a small,
local change.

## Goals

1. One **Services** tab: a list of named connections. Each has a kind (HTTP or WebSocket for now),
   address, API key, model, language, and its own Test button.
2. Dictation tab: one **Service** dropdown: `This PC` + every connection dictation can use.
3. Transcription tab: one **Service** dropdown for recordings: `This PC` + every connection
   that can transcribe a recording file.
4. Adding a provider (Groq, OpenAI, Deepgram...) = one new kind, or for an OpenAI-compatible one
   only a preset.
5. Old config files load and keep working with no user action.

## Non-goals

- Different models per feature on one connection. Make two connections instead.
- Fallback chains ("try A, then B").
- Live-testing the Groq and OpenAI presets (user's decision: ship them untested; a rejected
  request shows as a clear error and is fixed then).
- Changing how any engine sends audio (phrases, clips, streams, Whisper Max meeting jobs).

## Anti-goals (a failure even if it works)

- A server choice hidden behind another switch, or picked in two places.
- Silently using another server when the chosen one is missing or broken.
- Breaking the daily-driver app, which reads and writes `/api/speech/settings`.

## Approaches considered

| | Approach | Trade-off |
|---|---|---|
| A | Two fixed slots: one HTTP server, one WebSocket server | Small (about 3 h) and maps onto today's config, but a third server (Groq) has no slot. |
| **B (chosen)** | A list of named connections, each with a `kind`; features pick one by id | About 6 h and a config migration, but any number of servers, and new providers slot in as kinds or presets. |

The user picked B because they plan to add Groq and others.

## Design

### Config (`config.toml`)

```toml
[[connections]]
id = "whisper-max"          # stable; generated from the name on create, never changed by a rename
name = "Whisper Max"
kind = "http"               # "http" = OpenAI-compatible; "ws" = office speech service WebSocket
base_url = "http://10.10.64.84:82/v1"
api_key = ""
model = "faster-whisper-large-v3"
language = "en"             # "" = auto-detect

[[connections]]
id = "office-ws"
name = "Office speech service"
kind = "ws"
base_url = "http://10.10.64.23:3050/v1"
api_key = ""
model = ""
language = "en"

[transcription]
service = "whisper-max"     # "local" or a connection id

[dictation]
service = "office-ws"       # "local" or a connection id
api_phrases = true          # http only: send each phrase while you talk
# ...existing dictation fields unchanged...
```

Rust (`config.rs`):

- `Connection { id, name, kind: ConnectionKind, base_url, api_key, model, language }`, sanitized
  like `SpeechApi` today (trim, no trailing `/`, `auto` → empty language).
- `ConnectionKind` enum: `Http`, `Ws`. Serde `rename_all = "lowercase"`, `#[serde(other)] Unknown`
  so a config written by a newer build still loads (an unknown kind shows as "not supported by
  this version" and can't be picked).
- Kinds now: `http`, `ws`, `claude` (Claude Code's speech-to-text with the user's Claude
  sign-in; no address or key: its one field is `config_dir`, the Claude Code folder, empty =
  `CLAUDE_CONFIG_DIR` else `%USERPROFILE%\.claude`, sanitized as `ClaudeVoice` is today). Kind
  fields a kind doesn't use stay empty.
- `ConnectionKind::caps() -> Caps { recordings: bool, dictation: bool }`: Http = both, Ws and
  Claude = dictation only. The UI and backend both filter by these.
- Claude dictation keeps today's code path (`socket_worker` with `claude_stt`, the token
  refresher poked on config apply); it reads `config_dir` from the chosen connection instead of
  `[claude]`. Test for a claude connection = read the sign-in in that folder
  (`claude_auth::current` + `usable` + `plan_name`): "Signed in (Max plan)" or "Not signed in:
  run `claude` once in a terminal". No audio is sent.
- `Service` = `Local` | `Connection(id)`; serialized as the string `"local"` or the id.
- `Config::connection(id) -> Option<&Connection>` and `Config::resolve(service) -> Result<Resolved, String>`:
  the user-facing error when the id is missing ("The service “X” was deleted. Pick another in
  Settings → Dictation.") or the kind can't do that job.
- `Connection::to_speech_api() -> SpeechApi` so `speech_api.rs`, `ws_stt.rs` and the dictation
  workers keep their current inputs. `SpeechApi` stays as an internal type, not a config section.

### Migration (old config → new)

Runs in `Config::parse` when `connections` is absent (the old file has no `[[connections]]`).
Pure and unit-tested:

| Old | New |
|---|---|
| `[speech_api]` with a `base_url` | connection `speech-api`, name "Speech API", kind http |
| `dictation.engine = "local"` | `dictation.service = "local"` |
| `engine = "api"`, `server = "same"` | `dictation.service = "speech-api"` |
| `engine = "api"`, `server = "custom"`, URL set | new http connection "Dictation server" with that URL/key; service = it |
| `engine = "ws"`, `server = "same"` | new ws connection "Speech API (WebSocket)" with the `[speech_api]` URL/key; service = it |
| `engine = "ws"`, `server = "custom"`, URL set | new ws connection "Dictation server" with that URL/key; service = it |
| `server = "custom"` with an empty URL | `dictation.service = "local"` (that setup never worked) |
| `dictation.model` set | copied onto the dictation connection it created (a copy of `speech-api` if it shared it) |
| `engine = "claude"` | new connection `claude`, name "Claude", kind claude, `config_dir` from `[claude]`; `dictation.service = "claude"` |
| (none) | `transcription.service = "speech-api"` if it exists, else `"local"` |

The old fields (`speech_api`, `claude`, `dictation.engine`, `server`, `server_url`,
`api_key`, `model`) are dropped on the next save. The first save after the upgrade writes the
new format.

### Backend use sites

- `dictation/mod.rs`: `api_endpoint()` / `uses_api` / `uses_socket` read the resolved
  `dictation.service` (`local` → transcriber; http → today's `api` paths with `api_phrases`;
  ws → today's `ws` path). A resolve error is the toast, as `endpoint_error` is today.
- `web_api/mod.rs`:
  - `/api/speech/jobs`, `/transcribe`: use `transcription.service` when it is an http connection.
    `configured` = that is true.
  - `/api/speech/settings` (daily-driver): GET returns the transcription connection's
    `{base_url, api_key, model, language, configured}`. PUT updates that connection, or creates
    `speech-api` and selects it when the service is `local`. The response shape is unchanged.
  - `POST /api/speech/test` takes a `Connection` and tests it by kind (http → `speech_api::test`,
    ws → `ws_stt::test`, claude → `claude_stt::test`). `/api/dictation/test` is removed: the
    Dictation tab tests the selected connection through `/api/speech/test`.

### Settings window

Tabs: `Recording | Dictation | Transcription | Services`.

**Services tab**
```
Services
Servers that turn speech into text. Dictation and Transcription each pick one.

┌ Whisper Max                     HTTP   Used by: Transcription  [Test] [⋯] ┐
│ Name      Whisper Max                                                     │
│ Address   http://10.10.64.84:82/v1                                        │
│ API key   ••••••  Show      Model  faster-whisper-large-v3   Language  English │
└───────────────────────────────────────────────────────────────────────────┘
┌ Office speech service      WebSocket   Used by: Dictation      [Test] [⋯] ┐
│ Name      Office speech service                                           │
│ Address   http://10.10.64.23:3050/v1                                      │
│ API key   (optional)  Show  Model  (optional: server default) Language  English │
└───────────────────────────────────────────────────────────────────────────┘
[ + Add service ▾ ]   Groq · OpenAI · Office speech service (WebSocket) · Claude · Other OpenAI-compatible server
```
- **Add service** presets fill the kind, name, address and a suggested model (Groq:
  `https://api.groq.com/openai/v1`, `whisper-large-v3-turbo`; OpenAI: `https://api.openai.com/v1`,
  `whisper-1`). The presets are a table in `frontend/src/lib/connections.ts`.
- **⋯** menu: Duplicate, Delete. Delete is disabled with a tooltip while Dictation or
  Transcription uses the connection.
- A Claude card shows only Name and "Claude Code folder" (with Browse…), and Test.
- The kind is fixed after creation (shown as a badge). To change it, duplicate and pick a preset.
- Test shows the result inline, like today.

**Dictation tab**: the "Transcribe with", "Dictation server", "Server URL", "API key" and "Model"
fields go away. In their place:
```
Service   [ Office speech service (WebSocket) ▾ ]   [Test]
          This PC · Whisper Max (HTTP) · Office speech service (WebSocket) · Manage services…
```
Below it, only what applies to that kind: http → "Send each phrase while I talk" (`api_phrases`);
local → "Paste the text" (`paste_mode`). The rest of the tab stays.

**Transcription tab**: a **Service** dropdown for recordings (`This PC` + http connections),
then the local transcriber card (Start/Stop, models), which only matters for `This PC`. The old
Speech API card moves to the Services tab.

**Recordings page**: the "Transcribe with" switch is **removed** (user's decision). Transcribe
always uses `transcription.service` from Settings → Transcription. The page's existing hints
follow that choice: with `This PC`, the "transcriber offline / no model" hints as today; with a
server that isn't set up, a hint "Set up the service in Settings → Transcription" linking to
`#/settings/transcription`. `lib/engine.ts` (`pickEngine`, localStorage) and its test are
deleted.

### Adding a provider later

- OpenAI-compatible (Groq, OpenAI, a self-hosted Whisper): a row in the presets table only.
- A different protocol (Deepgram, AssemblyAI): a new `ConnectionKind` variant + its `caps()` +
  a client module next to `speech_api.rs` / `ws_stt.rs` + a dispatch arm in the dictation workers
  and the speech jobs + a kind entry (label, fields) in `connections.ts`.

## Testing (test first)

- `config.rs`: each migration row; round-trip save/load; unknown kind loads; resolve errors
  (deleted id, ws for recordings).
- `web_api/mod.rs`: `/api/speech/settings` GET/PUT on both shapes; test endpoint dispatch by kind;
  jobs use `transcription.service`.
- `dictation/*`: the endpoint chosen per service.
- `frontend/src/lib/connections.ts` (pure): presets, id from name (unique), choices per feature
  (filtered by caps), "used by", can-delete. `settingsTabs.ts`: `connections` → services tab,
  `transcription` → transcription tab.

## Calls made after the builder review (marked as Claude's calls; the user can overrule)

1. **`/api/speech/*` for daily-driver.** The `/api/speech/*` routes use the *recordings HTTP
   connection*: `transcription.service` when that is an http connection, else the first http
   connection, else none. GET returns it (`configured:false` and empty fields when there is
   none). PUT updates it in place, or creates `speech-api` when no http connection exists. PUT
   **never changes** `transcription.service` or `dictation.service`. If dictation uses the same
   connection, the PUT changes it for dictation too: one connection is one set of settings. An
   empty `base_url` is kept as is (`configured:false`), the same as today. `POST /api/speech/test`
   without a `kind` is treated as http.
2. **Migrating an empty custom server.** `server = "custom"` with an empty `server_url` migrates
   as if it were `server = "same"`. The user's own screen showed "Same as Speech API", and
   `[speech_api]` is the only server they had set up. If no URL is set anywhere (no `[speech_api]`
   either), dictation migrates to `local`, which is also the default for new installs.
3. **Unknown kinds survive a save.** `kind` is kept as the raw string, and fields this build
   doesn't know are kept (`#[serde(flatten)] extra`). An older build shows such a connection as
   "not supported by this version" and writes it back unchanged.
4. **WebSocket fields (user's decision).** A ws card asks for the same fields as an http card:
   Name, Address, API key, Model name and Language. API key and Model are **optional** (user's
   decision): a ws connection counts as set up with an address alone. A blank key sends no
   auth headers; a blank model leaves `model=` out of the WebSocket URL so the server uses its
   own default. When set, the model goes in `model=` and the key as `Authorization: Bearer` +
   `X-API-Key` (as `ws_stt` does today). Migrated ws connections copy the `[speech_api]` model
   and language.

## Left to the builder

- The exact id slug rule (lowercase, dashes, `-2` suffix on clash).
- Component split for the Services cards.
- README and `docs/architecture.md` updates.
