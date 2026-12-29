# Dictation: endpoint, WebSocket engine, system audio, shortcut — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Dictation gets a `ctrl+alt+D` start/stop hotkey, a system-audio input, its own server URL, and a WebSocket engine for the office speech service.

**Architecture:** Config gains `[hotkeys] dictation` and `[dictation] source/server/server_url/api_key/model` plus `engine = "ws"`. The Claude streaming worker becomes protocol-generic (`StreamProto` trait) so Claude and the speech service share one tested worker. A new `dictation/ws_stt.rs` holds the speech-service URL building, message parsing, connection and Test.

**Tech Stack:** Rust (tungstenite 0.30, rustls), Svelte 5 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-16-dictation-endpoint-source-shortcut-design.md`

## Global Constraints

- Leave every change uncommitted (CLAUDE.md rule 1). "Checkpoint" steps below mean: run the tests, do not commit.
- Test first for each logic change. No tests for `backend/transcriber/`.
- Build and test from PowerShell only: `.\build.ps1 -Test`, or `cargo test --lib <filter>` in `backend/recorder` with `RC_PATH`, `CMAKE_GENERATOR=Ninja`, `CFLAGS=/FS` set; `npm test` in `frontend`.
- `npm run check` stays at 0 errors, 0 warnings.
- Old config files load unchanged: every new field has a serde default (`dictation = "ctrl+alt+D"`, `source = "mic"`, `server = "same"`, `server_url = ""`, `api_key = ""`, `model = ""`).
- Speech service protocol (verified on gpu23 `~/speechservice/backend/app/api/v1/endpoints/stt.py`): the first client message MUST be text (`{"type":"init","chunk_ms":200}`); the server reads it with `receive_text` and a binary first frame breaks the handshake. Then `ready` → binary s16le 16 kHz mono → `utterance` events → client `{"type":"session_end"}` → server flushes, sends the last utterances, closes.
- Do not start a second tray. Live checks use `#[ignore]` tests and `AUDCAP_CONFIG`.

## Review Focus

1. Custom server chosen but `server_url` empty → API/WS dictation must fail with a toast ("Set the dictation server URL"), not fall back silently to the shared URL. Test in Task 1 (`endpoint` returns an unconfigured SpeechApi) and Task 3 (`ws_url` error).
2. `base_url` without `/v1` (e.g. `http://10.10.64.23:3050`) → the WS URL must still be `.../v1/audio/transcriptions/ws`. Test in Task 3.
3. `https://` base → `wss://` with TLS; `http://` → plain `ws://`. Test in Task 3 (URL) and the connect code path picks TLS by scheme.
4. Last utterance after `session_end` takes longer than Claude's 1.5 s quiet window (Whisper large ~1 s+) → WS engine waits for the server's close (up to 15 s), so the tail is not lost. Test in Task 2 (`ws_waits_for_the_server_close`).
5. API key set → handshake carries both auth headers, and a 401/403 gives "The speech server refused the API key." without the key in the text. Test in Task 3 (`a_refused_key_is_reported_without_the_key`, local TcpListener answering 401).
6. Hotkey pressed while dictation is disabled, or while a hold is in progress → disabled: nothing; hold: becomes hands-free (same as a double-tap). Test in Task 5.

---

### Task 1: Config fields

**Files:**
- Modify: `backend/recorder/src/config.rs`

**Interfaces:**
- Produces:
  - `Hotkeys { …, pub dictation: String }`, default `"ctrl+alt+D"`.
  - `pub enum DictationSource { #[default] Mic, System }` (serde lowercase).
  - `pub enum DictationServer { #[default] Same, Custom }` (serde lowercase).
  - `DictationEngine::Ws` (serde `"ws"`).
  - `Dictation { …, pub source: DictationSource, pub server: DictationServer, pub server_url: String, pub api_key: String, pub model: String }`.
  - `impl Dictation { pub fn endpoint(&self, shared: &SpeechApi) -> SpeechApi }`: `Same` → `shared` with `model` replaced when `self.model` is non-empty; `Custom` → `base_url = server_url`, `api_key = self.api_key`, model as above, `language = shared.language`. Result is `.sanitized()`.
  - `Config::sanitized` trims `server_url` (trailing `/` removed), `api_key` and `model`.

- [ ] **Step 1: Write the failing tests** in `config.rs` tests:

```rust
#[test]
fn dictation_shortcut_defaults_to_ctrl_alt_d_and_old_configs_get_it() {
    assert_eq!(Config::default().hotkeys.dictation, "ctrl+alt+D");
    assert_eq!(Config::parse("[hotkeys]\npause = \"F9\"\n").unwrap().hotkeys.dictation, "ctrl+alt+D");
}

#[test]
fn dictation_source_server_and_ws_engine_round_trip() {
    let c = Config::parse("[dictation]\nsource = \"system\"\nserver = \"custom\"\nserver_url = \" http://10.10.64.23:3050/v1/ \"\nengine = \"ws\"\nmodel = \" parakeet \"\n").unwrap();
    assert_eq!(c.dictation.source, DictationSource::System);
    assert_eq!(c.dictation.server, DictationServer::Custom);
    assert_eq!(c.dictation.server_url, "http://10.10.64.23:3050/v1");
    assert_eq!(c.dictation.engine, DictationEngine::Ws);
    assert_eq!(c.dictation.model, "parakeet");
    let back = Config::parse(&c.to_toml()).unwrap();
    assert_eq!(back.dictation, c.dictation);
    let d = Config::default().dictation;
    assert_eq!((d.source, d.server, d.server_url.as_str(), d.model.as_str()), (DictationSource::Mic, DictationServer::Same, "", ""));
}

#[test]
fn dictation_endpoint_is_the_speech_api_or_the_custom_url() {
    let shared = SpeechApi { base_url: "http://a:1/v1".into(), api_key: "k".into(), model: "m".into(), language: "en".into() };
    let mut d = Dictation::default();
    assert_eq!(d.endpoint(&shared), shared);
    d.model = "parakeet".into();
    assert_eq!(d.endpoint(&shared).model, "parakeet");
    d.server = DictationServer::Custom;
    d.server_url = "http://b:2/v1".into();
    d.api_key = " dk ".into();
    let e = d.endpoint(&shared);
    assert_eq!((e.base_url.as_str(), e.api_key.as_str(), e.model.as_str(), e.language.as_str()), ("http://b:2/v1", "dk", "parakeet", "en"));
    d.server_url.clear();
    assert!(!d.endpoint(&shared).configured(), "custom without a URL is not set up");
}
```

- [ ] **Step 2: Run** `cargo test --lib config::` → FAIL (unknown fields/types).
- [ ] **Step 3: Implement** the Interfaces above. Fix the existing `hotkeys.rs` test struct literal (`dictation: String::new()`) so the crate compiles.
- [ ] **Step 4: Run** `cargo test --lib config::` → PASS.

### Task 2: Protocol-generic streaming worker

**Files:**
- Modify: `backend/recorder/src/dictation/mod.rs`, `backend/recorder/src/dictation/claude_stt.rs`

**Interfaces:**
- Produces in `dictation/claude_stt.rs` (shared by both socket engines):

```rust
pub trait StreamProto: Send {
    /// "Claude" / "the speech server": used in the dropped-connection toasts.
    fn name(&self) -> &'static str;
    /// Sent first, before any audio.
    fn hello(&self) -> String;
    /// Sent every `keepalive` while streaming; None = never.
    fn keepalive(&self) -> Option<String>;
    /// Sent when the frames end.
    fn close(&self) -> String;
    fn message(&mut self, text: &str) -> Option<Event>;
    /// Text not yet ended by the server, once.
    fn finish(&mut self) -> Option<String>;
}
```

  `impl StreamProto for Transcript`: name `"Claude"`, hello and keepalive `{"type":"KeepAlive"}`, close `{"type":"CloseStream"}`, `message`/`finish` = the existing methods.
- `claude_worker` is renamed `socket_worker(proto: Box<dyn StreamProto>, open: Opener, frames, confirmed, cancel, tx, t: ClaudeTimings)` (rename `ClaudeTimings` → `SocketTimings`, keep `REAL`, add `WS: quiet 15 s, close_max 15 s, keepalive 8 s, token_wait 20 s`). Toasts use `proto.name()`: `"The connection to {name} dropped; the rest wasn't transcribed."` and `"The connection to {name} dropped ({detail})."`.

- [ ] **Step 1: Write the failing tests** in the existing socket-worker test module (`mod.rs` ~line 1145). Change the `start` helper to take a `Box<dyn StreamProto>`; all existing Claude tests pass `Box::new(Transcript::new())` and keep their assertions. Add, using a test proto whose hello is `"H"`, keepalive `None`, close `"C"`, and whose `message` maps any text `t` to `Event::Phrase(t)`:

```rust
#[test]
fn hello_goes_first_and_close_message_last_with_no_keepalive() {
    // stream frames past FAST.keepalive, release
    // log.texts == ["H", "C"], log.audio non-empty, first send was "H" before any audio
}

#[test]
fn ws_waits_for_the_server_close() {
    // timings: quiet 15 s, close_max 15 s; script replies "late" 300 ms after "C", then Closed
    // pieces == ["late"]; Done(Ok(1)); finished well under 15 s
}

#[test]
fn drop_toast_names_the_service() {
    // proto name "the speech server", socket errors after one phrase
    // WorkerMsg::Dropped("The connection to the speech server dropped; the rest wasn't transcribed.")
}
```

- [ ] **Step 2: Run** `cargo test --lib dictation::` → FAIL (no `StreamProto`).
- [ ] **Step 3: Implement** the trait, the `Transcript` impl, the rename, and replace the three hard-coded strings and `DROPPED` in the worker.
- [ ] **Step 4: Run** `cargo test --lib dictation::` → all PASS, including the untouched Claude tests.

### Task 3: `dictation/ws_stt.rs` — speech-service WebSocket

**Files:**
- Create: `backend/recorder/src/dictation/ws_stt.rs` (add `pub mod ws_stt;` in `dictation/mod.rs`)
- Modify: `backend/recorder/src/dictation/claude_stt.rs` (split `connect` so the TLS/handshake part is reusable)

**Interfaces:**
- Consumes: `claude_stt::{StreamProto, Event, SttSocket}`, `config::SpeechApi`.
- Produces:
  - `pub fn ws_url(api: &SpeechApi) -> Result<String, String>`: `http→ws`, `https→wss`; strips a trailing `/v1`, appends `/v1/audio/transcriptions/ws?model=<enc>` and `&language=<enc>` when language is non-empty. Empty base → `Err("Set the dictation server URL.")`; other scheme → `Err("The server URL must start with http:// or https://.")`; empty model → `Err("Set the model name.")`.
  - `pub struct Utterances;` implementing `StreamProto`: name `"the speech server"`, hello `{"type":"init","chunk_ms":200}`, keepalive `None`, close `{"type":"session_end"}`; `message`: `utterance` with non-empty trimmed `text` → `Phrase`, `error` → `ServerError(detail)`, else `None`; `finish` → `None`.
  - `pub fn open(api: &SpeechApi) -> Result<Box<dyn SttSocket>, String>`: connects (10 s timeout, `Authorization: Bearer <key>` and `X-API-Key: <key>` (both marked sensitive) only when the key is non-empty; the key never appears in an error or log, TLS only for `wss`), errors as user text: `"No connection to <host:port>."` / 401 or 403 → `"The speech server refused the API key."` / `"The speech server refused the connection (HTTP n)."`.
  - `pub fn test(api: &SpeechApi) -> claude_stt::TestResult`: open, send hello, wait up to 60 s (model load) for `ready` → `ok: true, "Ready with <model> in <ms> ms"`; an `error` message → `ok: false, <detail>`; then send close and close.
  - In `claude_stt.rs`: `pub(crate) fn handshake(request, host_port: &str, tls: bool) -> Result<Box<dyn SttSocket>, (u16, String)>` used by both `connect`s (Claude passes `"api.anthropic.com:443"`, `true`).

- [ ] **Step 1: Write the failing tests** in `ws_stt.rs`:

```rust
#[test]
fn url_from_a_v1_base_or_a_bare_host() {
    let api = |b: &str| SpeechApi { base_url: b.into(), api_key: String::new(), model: "parakeet".into(), language: "en".into() };
    assert_eq!(ws_url(&api("http://10.10.64.23:3050/v1")).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws?model=parakeet&language=en");
    assert_eq!(ws_url(&api("http://10.10.64.23:3050")).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws?model=parakeet&language=en");
    assert!(ws_url(&api("https://x.example/v1")).unwrap().starts_with("wss://x.example/v1/"));
}

#[test]
fn url_errors_are_for_the_user() {
    // empty base → "Set the dictation server URL."; "ftp://x" → scheme message; empty model → "Set the model name."
    // empty language → no "&language="; model "a b" → "model=a%20b"
}

#[test]
fn utterances_become_phrases_and_errors_are_reported() {
    let mut u = Utterances;
    assert_eq!(u.hello(), r#"{"type":"init","chunk_ms":200}"#);
    assert_eq!(u.close(), r#"{"type":"session_end"}"#);
    assert_eq!(u.keepalive(), None);
    assert_eq!(u.message(r#"{"type":"ready","request_id":"r"}"#), None);
    assert_eq!(u.message(r#"{"type":"utterance","text":" hi there ","inference_ms":90}"#), Some(Event::Phrase("hi there".into())));
    assert_eq!(u.message(r#"{"type":"utterance","text":"  "}"#), None);
    assert_eq!(u.message(r#"{"type":"error","detail":"Model 'x' not registered."}"#), Some(Event::ServerError("Model 'x' not registered.".into())));
    assert_eq!(u.finish(), None);
}

#[test]
fn a_refused_key_is_reported_without_the_key() {
    // local TcpListener: reads the handshake, asserts it has "authorization: Bearer sk-x" and "x-api-key: sk-x", answers HTTP 401
    // test(&api with key "sk-x") → ok false, text == "The speech server refused the API key.", !text.contains("sk-x")
}

#[test]
fn test_without_a_server_fails_fast() {
    // base "http://127.0.0.1:1/v1": ok == false, text starts "No connection", < 2 s
}

#[test]
#[ignore = "needs the office speech service: AUDCAP_TEST_WS_BASE=http://10.10.64.23:3050/v1"]
fn live_test_gets_ready() { /* test(&api) .ok with model "parakeet" */ }
```

- [ ] **Step 2: Run** `cargo test --lib ws_stt` → FAIL.
- [ ] **Step 3: Implement.** Percent-encode the query with `tungstenite::http::Uri`-safe encoding (a small helper is fine: alnum and `-._~` pass, others `%XX`).
- [ ] **Step 4: Run** `cargo test --lib ws_stt` and `cargo test --lib claude_stt` → PASS. Run the ignored live test once against gpu23: `$env:AUDCAP_TEST_WS_BASE='http://10.10.64.23:3050/v1'; cargo test --lib live_test_gets_ready -- --ignored`.

### Task 4: Dictation wiring — engine, endpoint, source

**Files:**
- Modify: `backend/recorder/src/dictation/mod.rs`, `backend/recorder/src/dictation/capture.rs`

**Interfaces:**
- Consumes: Task 1 `Dictation::endpoint`, `DictationSource`; Task 2 `socket_worker`, `SocketTimings::WS`; Task 3 `ws_stt::{open, Utterances}`.
- Produces:
  - `capture.rs`: `pub(super) fn feed_source(cfg: &Config) -> (Source, Option<String>)` — `Mic` → (`Source::Mic`, `mic_device` or None), `System` → (`Source::System`, `system_device` or None). `Capture::start` uses it.
  - `mod.rs`: `fn uses_warm_mic(d: &config::Dictation) -> bool` = `mic_ready != Off && source == Mic`; used by `sync_warm` and `StartCapture` (with `System` the warm mic is closed and never opened).
  - `fn streams_socket(&self) -> bool` = engine `Claude | Ws`; replaces `uses_claude()` in `StartCapture` (frames instead of phrases), `finish` (→ `finish_claude`, rename `finish_stream`) and `ensure_server` (no local service for `Ws`).
  - `StartCapture` with `Ws`: `let api = cfg.dictation.endpoint(&cfg.speech_api)`; opener `move |_, _| ws_stt::open(&api)`; `socket_worker(Box::new(Utterances), open, …, SocketTimings::WS)`.
  - `Api` engine: `api_stream_worker` / `api_worker` get `cfg.dictation.endpoint(&cfg.speech_api)` instead of `cfg.speech_api`.

- [ ] **Step 1: Write the failing tests:**

```rust
// capture.rs
#[test]
fn source_picks_the_mic_or_the_speakers_loopback() {
    let mut c = Config::default();
    c.mic_device = "MIC".into(); c.system_device = "SPK".into();
    assert_eq!(feed_source(&c), (Source::Mic, Some("MIC".into())));
    c.dictation.source = DictationSource::System;
    assert_eq!(feed_source(&c), (Source::System, Some("SPK".into())));
    c.system_device.clear();
    assert_eq!(feed_source(&c), (Source::System, None));
}

// mod.rs
#[test]
fn the_warm_mic_is_only_for_the_mic() {
    let mut d = DictationConfig { mic_ready: MicReady::Always, ..Default::default() };
    assert!(uses_warm_mic(&d));
    d.source = DictationSource::System;
    assert!(!uses_warm_mic(&d));
    d.source = DictationSource::Mic; d.mic_ready = MicReady::Off;
    assert!(!uses_warm_mic(&d));
}

#[test]
fn the_api_worker_uses_the_dictation_endpoint() {
    // counting_api() server; shared SpeechApi base = unreachable, dictation server = Custom with the counting URL
    // api_worker(cfg.dictation.endpoint(&shared), …) → the counting server got 1 request
}
```

- [ ] **Step 2: Run** `cargo test --lib dictation::` → FAIL.
- [ ] **Step 3: Implement** the Interfaces.
- [ ] **Step 4: Run** `cargo test --lib` → all PASS.

### Task 5: `ctrl+alt+D` hotkey

**Files:**
- Modify: `backend/recorder/src/tray.rs`, `backend/recorder/src/hotkeys.rs`, `backend/recorder/src/app.rs`, `backend/recorder/src/dictation/mod.rs`

**Interfaces:**
- Produces: `MenuCommand::Dictate` (hotkey only, no tray item); `parse_bindings` adds `(MenuCommand::Dictate, &cfg.dictation)` last; `app.rs` `on_command`: `MenuCommand::Dictate => self.dictation.shortcut()`; `Dictation::shortcut(&mut self)`: when `cfg.dictation.enabled`, `self.on_gesture(Gesture::DoubleTap)`, else nothing.

- [ ] **Step 1: Write the failing tests:**

```rust
// hotkeys.rs: default_bindings_parse now expects 5 bindings, the last
// (MenuCommand::Dictate, HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyD)).

// dictation/mod.rs
#[test]
fn the_shortcut_is_a_double_tap_only_when_dictation_is_on() {
    // a Dictation without raw input (the constructor used by existing tests, or a small
    // `queue_after_shortcut(enabled) -> Vec<Input>` pure helper if `Dictation::new` opens devices)
    // enabled → queue == [Input::Gesture(Gesture::DoubleTap)]; disabled → empty
}
```

The controller already turns `DoubleTap` into start (Idle), hands-free (Pending/Hold) and finish (Toggle); its tests cover that.

- [ ] **Step 2: Run** `cargo test --lib hotkeys:: dictation::` → FAIL.
- [ ] **Step 3: Implement.** `paste.rs` already waits for held modifiers before Ctrl+V, so a paste right after `ctrl+alt+D` is safe.
- [ ] **Step 4: Run** `cargo test --lib` → PASS.

### Task 6: Test endpoint

**Files:**
- Modify: `backend/recorder/src/web_api/mod.rs`

**Interfaces:**
- Produces: `POST /api/dictation/test`, body = a whole `Config` (the Settings form) → `cfg.dictation.endpoint(&cfg.speech_api)`; engine `Ws` → `ws_stt::test`, else `speech_api::test` (adapted to `{ok, text}`). Reply `{ok: bool, text: string}`. Window only: not added to `server.rs` `ROUTES`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn dictation_test_reports_a_missing_custom_url() {
    // body: Config default with dictation.engine = ws, server = custom, server_url = ""
    // 200, {ok:false, text:"Set the dictation server URL."}
}

#[test]
fn the_tray_server_does_not_route_dictation_test() {
    assert!(!crate::web_api::server::ROUTES.iter().any(|r| r.starts_with("dictation")));
}
```

- [ ] **Step 2: Run** `cargo test --lib web_api::` → FAIL.
- [ ] **Step 3: Implement** the route next to `speech/test`.
- [ ] **Step 4: Run** `cargo test --lib web_api::` → PASS.

### Task 7: Settings UI

**Files:**
- Create: `frontend/src/lib/dictation.ts`, `frontend/src/lib/dictation.test.ts`
- Modify: `frontend/src/lib/api.ts`, `frontend/src/routes/Settings.svelte`, `frontend/src/lib/config.test.ts`, `frontend/src/lib/settingsTabs.test.ts` (fixtures get the new fields)

**Interfaces:**
- Consumes: `POST /api/dictation/test` (Task 6).
- Produces:
  - `api.ts`: `DictationEngine = 'local' | 'api' | 'ws'`, `DictationSource = 'mic' | 'system'`, `DictationServer = 'same' | 'custom'`; `Config.hotkeys.dictation`; `Config.dictation.{source, server, server_url, api_key, model}`; `local.testDictation(cfg: Config): Promise<{ok: boolean; text: string}>`.
  - `dictation.ts`: `dictationEndpoint(d: Config['dictation'], s: SpeechApi): { base_url: string; model: string }` (mirrors `Dictation::endpoint`) and `endpointMissing(d, s): string | null` (`'Set the dictation server URL.'`, `'Set up the Speech API on the Transcription tab first.'`, `'Set the model name.'`, or null).
  - Settings:
    - Recording tab Hotkeys card: 5th row `['dictation', 'Dictation (hands-free start / stop)']`.
    - Dictation tab: `Audio input` Segmented (`Microphone` / `System audio`, help: "System audio transcribes what your speakers play: handy for testing with a video."). `Keep the mic ready` is hidden when System audio is chosen.
    - `Transcribe with` options: `Transcriber`, `Speech API`, `WebSocket`. Help for `ws`: "Audio streams to the speech server while you talk; each sentence comes back as it ends."
    - When engine is `api` or `ws`: `Dictation server` Segmented (`Same as Speech API` / `Custom`), a URL input and a password-type `API key` input when Custom (placeholder `http://10.10.64.23:3050/v1`; key help: "Sent as Authorization: Bearer and X-API-Key. Empty = none."), a `Model` input with the `SPEECH_MODELS` datalist (placeholder = the Speech API model), a `Test` button showing `text` (green when ok), disabled with the `endpointMissing` text shown when that is non-null.

- [ ] **Step 1: Write the failing tests** in `dictation.test.ts`:

```ts
const s = { base_url: 'http://a:1/v1', api_key: 'k', model: 'm', language: 'en' }
const d = { source: 'mic', server: 'same', server_url: '', model: '', engine: 'ws' } as Config['dictation']
test('same server uses the speech API values, a model overrides', () => {
  expect(dictationEndpoint(d, s)).toEqual({ base_url: 'http://a:1/v1', model: 'm' })
  expect(dictationEndpoint({ ...d, model: 'parakeet' }, s).model).toBe('parakeet')
})
test('custom server uses its URL', () => {
  expect(dictationEndpoint({ ...d, server: 'custom', server_url: ' http://b:2/v1/ ' }, s).base_url).toBe('http://b:2/v1')
})
test('what is missing, in order', () => {
  expect(endpointMissing({ ...d, server: 'custom' }, s)).toBe('Set the dictation server URL.')
  expect(endpointMissing(d, { ...s, base_url: '' })).toBe('Set up the Speech API on the Transcription tab first.')
  expect(endpointMissing(d, { ...s, model: '' })).toBe('Set the model name.')
  expect(endpointMissing(d, s)).toBeNull()
})
```

- [ ] **Step 2: Run** `npm test -- dictation` → FAIL.
- [ ] **Step 3: Implement** `dictation.ts`, the types, the fixtures, and the Settings controls.
- [ ] **Step 4: Run** `npm test` → PASS; `npm run check` → 0 errors, 0 warnings.

### Task 8: Docs and full check

**Files:**
- Modify: `docs/architecture.md`, `README.md`

- [ ] **Step 1:** `architecture.md`: file table row for `src/dictation/ws_stt.rs`; `dictation/mod.rs` row mentions `socket_worker` + `StreamProto` (Claude and `ws`), `source`, `shortcut`; `hotkeys.rs` row; Config section lists `[hotkeys] dictation`, `[dictation] source / server / server_url / api_key / model`, `engine = "ws"`; `web_api` row lists `POST /api/dictation/test`.
- [ ] **Step 2:** `README.md`: dictation section gets the shortcut, System audio input, and the WebSocket engine with the office server example.
- [ ] **Step 3: Run** `.\build.ps1 -Test` → all Rust and frontend tests PASS; `.\build.ps1 -Dev` builds.
- [ ] **Step 4: Live check (optional, user's call):** with `AUDCAP_CONFIG` pointing at a scratch config, the `#[ignore]` `live_test_gets_ready` against gpu23. The tray itself is restarted by the user.
