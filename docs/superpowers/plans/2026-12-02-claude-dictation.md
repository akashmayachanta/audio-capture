# Claude Subscription Dictation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A third dictation engine, **Claude**, that streams the mic live to Claude Code's `/voice` speech-to-text WebSocket using the Claude Code sign-in in a user-chosen folder.

**Architecture:** `claude_auth` reads/refreshes the OAuth token from `<dir>\.credentials.json` (refresh = Claude Code CLI with `CLAUDE_CONFIG_DIR`). `dictation::claude_stt` holds the pure message assembler plus a `tungstenite` socket behind a trait. The dictation capture gains a live 20 ms frame feed; a `claude_worker` thread decimates to 16 kHz, streams once the press is confirmed, and turns server endpoints into the existing `WorkerMsg::Piece` flow.

**Tech Stack:** Rust (tungstenite + rustls/ring + webpki-roots, windows 0.62), Svelte 5 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2026-12-02-claude-dictation-design.md`

## Global Constraints

- **Never commit** (repo CLAUDE.md): every task ends with the work left uncommitted. Do not `git commit`, branch or push.
- Run cargo from **PowerShell** in `backend/recorder` (Git Bash's `/usr/bin/link` shadows MSVC). Iterate with `cargo test --lib`; network/hardware tests are `#[ignore]`.
- Never run a second `audcap.exe` tray for tests.
- The OAuth token appears only in the `Authorization` header: never in logs, `config.toml`, any web API reply, error text or toast. Dictated text is never logged.
- Endpoint: `wss://api.anthropic.com/api/ws/speech_to_text/voice_stream?encoding=linear16&sample_rate=16000&channels=1&endpointing_ms=300&utterance_end_ms=1000&use_conversation_engine=true`; headers `Authorization: Bearer <token>`, `x-app: cli`, `User-Agent: claude-cli/audcap (external, cli)`.
- Timings: KeepAlive every 8 s; after `CloseStream`, finish 1.5 s after the last server message or at most 10 s after closing; a dictation waits at most 20 s for a token; background refresh when the token expires within 15 min; a dictation uses a token valid ≥ 60 s more; background backoff 5 min after a failed refresh; CLI timeouts 30 s (`auth status`) and 90 s (`-p`).
- Meetings / Recordings page are unchanged. Local and Speech API dictation behave exactly as before.
- Frontend: `npm test` green and `npm run check` at 0 errors / 0 warnings.

## Review Focus

1. **First dictation after sleep with an expired token** — refresh happens within the 20 s limit or a "Couldn't refresh the Claude sign-in" toast appears; never a hang. → Task 2 test `access_token_gives_up_at_the_deadline`.
2. **Wi-Fi drops mid hands-free dictation** — text already received stays pasted/pasted at end, the capture stops, a toast says the rest wasn't transcribed. → Task 7 tests `a_drop_after_text_reports_dropped_not_error`, controller test in Task 5 `stream_end_while_listening_finishes`.
3. **Esc while the token is refreshing / socket connecting** — no audio sent afterwards, nothing pasted. → Task 7 test `cancel_during_connect_sends_nothing`.
4. **Folder pasted from Explorer "Copy as path"** (surrounding quotes, trailing `\`, spaces) works. → Task 1 test `claude_dir_is_trimmed_and_unquoted`.
5. **Right Alt tap (<300 ms) or AltGr shortcut** opens no socket; a release at ≥300 ms before the confirm tick still transcribes. → Task 7 tests `a_tap_never_connects`, `finishing_without_confirm_still_connects`.

---

### Task 1: Config — `[claude]` and `engine = "claude"`

**Files:**
- Modify: `backend/recorder/src/config.rs` (enum `DictationEngine` ~l.36, struct after `SpeechApi` ~l.118, `Config` fields/default/sanitized)

**Interfaces:**
- Produces: `DictationEngine::Claude` (serde `"claude"`); `pub struct ClaudeVoice { pub config_dir: String }` (`#[serde(default)]`, `Default`), method `sanitized(self) -> Self`; `Config.claude: ClaudeVoice` (TOML section `[claude]`).

- [ ] **Step 1: Write the failing tests** in `config.rs` tests:

```rust
#[test]
fn dictation_engine_can_be_claude() {
    let c = Config::parse("[dictation]\nengine = \"claude\"\n").unwrap();
    assert_eq!(c.dictation.engine, DictationEngine::Claude);
    assert!(c.to_toml().contains("engine = \"claude\""));
}

#[test]
fn claude_dir_defaults_to_empty_and_round_trips() {
    assert_eq!(Config::parse("").unwrap().claude.config_dir, "");
    let c = Config::parse("[claude]\nconfig_dir = 'C:\\Users\\me\\.claude-x'\n").unwrap();
    assert_eq!(Config::parse(&c.to_toml()).unwrap().claude.config_dir, r"C:\Users\me\.claude-x");
}

#[test]
fn claude_dir_is_trimmed_and_unquoted() {
    let c = Config::parse("[claude]\nconfig_dir = '  \"C:\\Users\\me\\.claude-x\\\" '\n").unwrap();
    assert_eq!(c.claude.config_dir, r"C:\Users\me\.claude-x");
}
```

- [ ] **Step 2: Run** `cargo test --lib config::` — Expected: FAIL (no `Claude` variant / `claude` field).
- [ ] **Step 3: Implement.** `ClaudeVoice::sanitized`: trim whitespace, strip one pair of surrounding `"`, trim again, strip trailing `\` / `/`. Call it from `Config::sanitized`. Doc comment on the field: "Claude Code folder whose sign-in dictation uses; empty = `CLAUDE_CONFIG_DIR`, else `%USERPROFILE%\.claude`."
- [ ] **Step 4: Run** `cargo test --lib config::` — Expected: PASS (all config tests).
- [ ] **Step 5:** Leave uncommitted.

---

### Task 2: `claude_auth` — read, refresh, wait limit, background refresher

**Files:**
- Create: `backend/recorder/src/claude_auth.rs`
- Modify: `backend/recorder/src/main.rs` (`mod claude_auth;`)

**Interfaces:**
- Consumes: `config::ClaudeVoice` (Task 1).
- Produces:
  - `pub fn resolve_dir(cfg: &ClaudeVoice) -> PathBuf`
  - `pub struct Credentials { pub access_token: String, pub expires_at_ms: i64, pub subscription_type: Option<String> }` (no `Debug` derive that prints the token: implement `Debug` manually as `Credentials { expires_at_ms, subscription_type, .. }`)
  - `pub fn parse_credentials(json: &str) -> Option<Credentials>`
  - `pub fn usable(c: &Credentials, now_ms: i64, margin_ms: i64) -> bool`
  - `pub fn plan_name(subscription: Option<&str>) -> Option<String>`
  - `pub fn find_claude() -> Option<PathBuf>`
  - `pub fn access_token(dir: &Path, deadline: Instant, cancel: &AtomicBool) -> Result<String, String>` (wraps `access_token_with`)
  - `fn access_token_with(read: &dyn Fn() -> Option<Credentials>, refresh: &dyn Fn(Duration) -> bool, now_ms: &dyn Fn() -> i64, deadline: Instant, cancel: &AtomicBool) -> Result<String, String>` (testable core)
  - `pub fn current(dir: &Path) -> Option<Credentials>` (read the file)
  - `pub struct Refresher` with `pub fn new() -> Self` and `pub fn poke(&self, dir: PathBuf)`

- [ ] **Step 1: Write the failing tests** (`#[cfg(test)] mod tests` in `claude_auth.rs`):

```rust
const FILE: &str = r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat-x","refreshToken":"r","expiresAt":1800000000000,"subscriptionType":"team"}}"#;

#[test] fn parses_the_claude_code_credentials_file() {
    let c = parse_credentials(FILE).unwrap();
    assert_eq!((c.access_token.as_str(), c.expires_at_ms, c.subscription_type.as_deref()), ("sk-ant-oat-x", 1_800_000_000_000, Some("team")));
}
#[test] fn missing_token_or_bad_json_is_none() {
    assert!(parse_credentials(r#"{"claudeAiOauth":{"expiresAt":1}}"#).is_none());
    assert!(parse_credentials("{not json").is_none());
    assert!(parse_credentials(r#"{"other":{}}"#).is_none());
}
#[test] fn debug_never_shows_the_token() {
    assert!(!format!("{:?}", parse_credentials(FILE).unwrap()).contains("sk-ant"));
}
#[test] fn usable_needs_the_margin_left() {
    let c = parse_credentials(FILE).unwrap();
    assert!(usable(&c, 1_800_000_000_000 - 61_000, 60_000));
    assert!(!usable(&c, 1_800_000_000_000 - 59_000, 60_000));
}
#[test] fn plan_names() {
    assert_eq!(plan_name(Some("max")).as_deref(), Some("Claude Max"));
    assert_eq!(plan_name(Some("pro")).as_deref(), Some("Claude Pro"));
    assert_eq!(plan_name(Some("team")).as_deref(), Some("Claude Team"));
    assert_eq!(plan_name(Some("enterprise")).as_deref(), Some("Claude Enterprise"));
    assert_eq!(plan_name(Some("")), None);
    assert_eq!(plan_name(None), None);
}
#[test] fn resolve_dir_prefers_the_config_value() {
    assert_eq!(resolve_dir(&ClaudeVoice { config_dir: r"D:\x".into() }), PathBuf::from(r"D:\x"));
}
#[test] fn a_valid_token_is_used_without_refreshing() { /* read → valid creds; refresh closure panics; Ok(token) */ }
#[test] fn an_expiring_token_is_refreshed_then_used() { /* first read expired, refresh returns true and flips a Cell so the second read is valid; Ok */ }
#[test] fn access_token_gives_up_at_the_deadline() {
    // read always expired; refresh sleeps for the Duration it is given (must be ≤ time left) and returns false;
    // deadline = now + 200 ms → Err containing "Couldn't refresh the Claude sign-in", elapsed < 1 s
}
#[test] fn signed_out_folder_says_so() {
    // read → None, refresh → false: Err containing "Not signed in to Claude Code"
}
#[test] fn cancel_stops_waiting() { /* cancel set before call: Err("cancelled") quickly, refresh not called */ }
```

- [ ] **Step 2: Run** `cargo test --lib claude_auth` — Expected: FAIL (module missing).
- [ ] **Step 3: Implement.**
  - `resolve_dir`: config value, else env `CLAUDE_CONFIG_DIR` (non-empty), else `directories::UserDirs` home `\.claude`.
  - `access_token_with`: if `cancel` → `Err("cancelled")`; read; if `usable(.., 60_000)` → Ok; else call `refresh(deadline - now)` (never past the deadline), re-read, Ok if usable; else Err: no credentials → `"Not signed in to Claude Code in <dir>. Run `claude` with CLAUDE_CONFIG_DIR set to it and sign in."` (the public wrapper fills `<dir>`), expired → `"Couldn't refresh the Claude sign-in. Check your connection, or run `claude` once."`.
  - Real refresh (`fn refresh_cli(dir, budget: Duration) -> bool`): take the named mutex `Local\AudCap.ClaudeRefresh` (`CreateMutexW` + `WaitForSingleObject(budget)` / `ReleaseMutex`; add feature `Win32_System_Threading` is already on); re-read (another process may have refreshed); run `<claude> auth status` (timeout min(30 s, budget)); re-read; if still not usable run `<claude> -p "Reply with just: ok" --model haiku` (timeout min(90 s, remaining)). Each run: `env CLAUDE_CONFIG_DIR=dir`, `creation_flags(0x0800_0000)` (CREATE_NO_WINDOW), stdin/stdout/stderr null, kill on timeout. Log only "claude auth: refreshing" / "refreshed" / "refresh failed (exit n / timed out)".
  - `find_claude`: search `PATH` dirs for `claude.exe` then `claude.cmd`; else `%USERPROFILE%\.local\bin\claude.exe`. Missing → refresh returns false and the error says "Claude Code isn't installed or not on PATH".
  - `Refresher`: one background thread at a time (`Arc<Mutex<State { running: bool, last_failed: Option<Instant> }>>`). `poke(dir)`: return if running or failed < 5 min ago; spawn: read; if not `usable(.., 15 * 60_000)` → `refresh_cli(dir, 90 s + 30 s)`; record failure.
- [ ] **Step 4: Run** `cargo test --lib claude_auth` — Expected: PASS.
- [ ] **Step 5: Add `#[ignore]` live test** `live_token_from_env_folder`: reads `AUDCAP_TEST_CLAUDE_DIR`, `access_token(dir, now+60 s, &false)` is Ok and non-empty (do not print it). Run once: `$env:AUDCAP_TEST_CLAUDE_DIR="$env:USERPROFILE\.claude-akash"; cargo test --lib live_token_from_env_folder -- --ignored` — Expected: PASS.
- [ ] **Step 6:** Leave uncommitted.

---

### Task 3: Pure speech-to-text parts — assembler, diagnosis, streaming decimator

**Files:**
- Create: `backend/recorder/src/dictation/claude_stt.rs` (pure parts only in this task)
- Modify: `backend/recorder/src/dictation/mod.rs` (`pub mod claude_stt;`)
- Modify: `backend/recorder/src/audio/extract.rs` (share the FIR, add `Decimator`)

**Interfaces:**
- Produces:
  - `pub const ENDPOINT: &str` (full URL with the query from Global Constraints), `pub const USER_AGENT: &str = "claude-cli/audcap (external, cli)"`
  - `pub enum Event { Phrase(String), ServerError(String) }`
  - `pub struct Transcript` with `new()`, `fn message(&mut self, text: &str) -> Option<Event>`, `fn finish(&mut self) -> Option<String>` (pending text, if non-empty)
  - `pub fn diagnose(status: u16, dir: &Path) -> String`
  - In `extract.rs`: `fn fir() -> [f32; 63]` (used by `decimate` and `Decimator`), `pub struct Decimator`, `Decimator::new()`, `fn push(&mut self, x: &[f32]) -> Vec<i16>` (48 kHz f32 in, 16 kHz i16 out; history kept across calls)

- [ ] **Step 1: Write the failing tests:**

```rust
// claude_stt.rs
#[test] fn interim_text_replaces_and_the_endpoint_emits_it() {
    let mut t = Transcript::new();
    assert_eq!(t.message(r#"{"type":"TranscriptInterim","data":"hello"}"#), None);
    assert_eq!(t.message(r#"{"type":"TranscriptText","data":"hello world"}"#), None);
    assert_eq!(t.message(r#"{"type":"TranscriptEndpoint"}"#), Some(Event::Phrase("hello world".into())));
    assert_eq!(t.message(r#"{"type":"TranscriptEndpoint"}"#), None, "nothing pending");
}
#[test] fn finish_gives_the_pending_text_once() {
    let mut t = Transcript::new();
    t.message(r#"{"type":"TranscriptText","data":"tail"}"#);
    assert_eq!(t.finish().as_deref(), Some("tail"));
    assert_eq!(t.finish(), None);
}
#[test] fn errors_carry_the_best_field() {
    let mut t = Transcript::new();
    assert_eq!(t.message(r#"{"type":"TranscriptError","description":"bad audio"}"#), Some(Event::ServerError("bad audio".into())));
    assert_eq!(t.message(r#"{"type":"error","error_code":"E1"}"#), Some(Event::ServerError("E1".into())));
}
#[test] fn unknown_types_bad_json_and_empty_text_are_ignored() {
    let mut t = Transcript::new();
    for m in [r#"{"type":"Metadata"}"#, "{nope", r#"{"type":"TranscriptText","data":""}"#] { assert_eq!(t.message(m), None); }
    assert_eq!(t.finish(), None);
}
#[test] fn diagnosis_by_status() {
    let d = Path::new(r"C:\c");
    assert!(diagnose(401, d).contains("Not signed in to Claude Code in C:\\c"));
    assert!(diagnose(403, d).contains("Not signed in"));
    assert!(diagnose(429, d).contains("busy"));
    assert!(diagnose(503, d).contains("isn't answering"));
    assert!(diagnose(0, d).contains("No connection"));
    assert!(diagnose(418, d).contains("HTTP 418"));
}

// extract.rs
#[test] fn decimator_chunked_equals_whole() {
    let x: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    let whole = Decimator::new().push(&x);
    let mut d = Decimator::new();
    let chunked: Vec<i16> = x.chunks(960).flat_map(|c| d.push(c)).collect();
    assert_eq!(whole, chunked);
    assert_eq!(whole.len(), 1600);
}
#[test] fn decimator_keeps_low_tones_and_drops_high_ones() { /* as the existing decimate test: 440 Hz RMS kept, 12 kHz RMS < 5% */ }
```

- [ ] **Step 2: Run** `cargo test --lib claude_stt` and `cargo test --lib extract` — Expected: FAIL (missing items).
- [ ] **Step 3: Implement.** `Transcript` per spec ("TranscriptText"/"TranscriptInterim" replace pending; "TranscriptEndpoint" emits; "TranscriptError"/"error" → `description` ▸ `message` ▸ `error_code` ▸ "transcription error"). `diagnose` texts: 401/403 "Not signed in to Claude Code in {dir}. Run `claude` there and sign in."; 429 "Claude's speech-to-text is busy; try again in a moment."; ≥500 "Claude's speech-to-text isn't answering; try again later."; 0 "No connection to Claude's speech-to-text. Check your internet connection."; else "Claude's speech-to-text refused the connection (HTTP {n})." `Decimator`: causal FIR over a 62-sample history + phase counter so output sample k uses input `3k`… (any consistent alignment; chunked == whole is the contract). `decimate` keeps its current behaviour, only uses `fir()`.
- [ ] **Step 4: Run** both filters — Expected: PASS, existing `extract` tests still pass.
- [ ] **Step 5:** Leave uncommitted.

---

### Task 4: The socket — tungstenite behind `SttSocket`, connect, Test

**Files:**
- Modify: `backend/recorder/Cargo.toml` (deps)
- Modify: `backend/recorder/src/dictation/claude_stt.rs`

**Interfaces:**
- Consumes: `claude_auth::{access_token, current, plan_name, resolve_dir}` (Task 2); `ENDPOINT`, `USER_AGENT`, `diagnose` (Task 3).
- Produces:
  - `pub enum Recv { Text(String), Nothing, Closed }`
  - `pub trait SttSocket: Send { fn send_text(&mut self, s: &str) -> Result<(), String>; fn send_audio(&mut self, pcm16le: &[u8]) -> Result<(), String>; fn recv(&mut self) -> Result<Recv, String>; fn close(&mut self); }` (`recv` waits ≤ 20 ms)
  - `pub fn connect(token: &str) -> Result<Box<dyn SttSocket>, (u16, String)>` (status 0 = no HTTP status)
  - `pub fn open(dir: &Path, deadline: Instant, cancel: &AtomicBool) -> Result<Box<dyn SttSocket>, String>`: token → connect; on 401 force one refresh (read again after `claude_auth` refresh) and retry once; other errors → `diagnose`.
  - `#[derive(Serialize)] pub struct TestResult { pub ok: bool, pub text: String }`; `pub fn test(dir: &Path) -> TestResult` (ok text: "Signed in (Claude Team); speech-to-text answered in N ms", plan omitted when unknown)

- [ ] **Step 1: Add dependencies** (versions matching `Cargo.lock`'s `rustls 0.23` / `webpki-roots 1`): `cargo add tungstenite --no-default-features --features handshake,__rustls-tls` (or the current feature that enables `Connector::Rustls`), `cargo add rustls --no-default-features --features ring,std,tls12`, `cargo add webpki-roots`. Run `cargo build` — Expected: builds; `cargo tree -d -e normal | Select-String rustls` shows a single `rustls` version.
- [ ] **Step 2: Implement `connect`:** `TcpStream::connect("api.anthropic.com:443")` with 10 s connect timeout; `rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))…with_root_certificates(webpki_roots)`; `tungstenite::client_tls_with_config(request, tcp, None, Some(Connector::Rustls(config)))` with the request built from `ENDPOINT` plus the three headers. After the handshake set the TCP read timeout to 20 ms; `recv` maps `WouldBlock`/`TimedOut` IO errors to `Recv::Nothing`, `Message::Close`/`ConnectionClosed` to `Closed`, text to `Text`, ignores binary/ping (tungstenite answers pings). Handshake `Error::Http(resp)` → `(resp.status(), …)`. Never include the token in an error string.
- [ ] **Step 3: Write and run the `#[ignore]` live test** `live_test_reports_signed_in`: `test(AUDCAP_TEST_CLAUDE_DIR)` → `ok == true`, text starts with "Signed in". Run with the env var as in Task 2 — Expected: PASS. Also `test(Path::new(r"C:\nope"))` → `ok == false` and text contains "Not signed in" (non-ignored unit test `test_with_a_folder_without_sign_in_fails_cleanly`; it must not touch the network, so check credentials before connecting).
- [ ] **Step 4: Run** `cargo test --lib claude_stt` — Expected: PASS.
- [ ] **Step 5:** Leave uncommitted.

---

### Task 5: Confirming a press — `HoldConfirmed`, `Action::Confirm`, `Input::StreamEnded`

**Files:**
- Modify: `backend/recorder/src/dictation/gesture.rs`
- Modify: `backend/recorder/src/dictation/controller.rs`

**Interfaces:**
- Produces: `Gesture::HoldConfirmed` (from `Detector::tick`, once, when the hold key has been down `HOLD_MS` without being cancelled; after `ShowOverlay`); `Action::Confirm` (this press is a dictation: the Claude worker may connect); `Input::StreamEnded` (the engine stopped while still listening: finish now).

- [ ] **Step 1: Write the failing tests:**

```rust
// gesture.rs
#[test] fn a_hold_is_confirmed_once_at_hold_ms() {
    let mut d = detector();
    down(&mut d, "RightAlt", 0);
    assert_eq!(d.tick(160), vec![Gesture::ShowOverlay]);
    assert_eq!(d.tick(299), vec![]);
    assert_eq!(d.tick(300), vec![Gesture::HoldConfirmed]);
    assert_eq!(d.tick(400), vec![]);
}
#[test] fn a_tick_late_past_hold_ms_reports_overlay_then_confirm() {
    let mut d = detector();
    down(&mut d, "RightAlt", 0);
    assert_eq!(d.tick(350), vec![Gesture::ShowOverlay, Gesture::HoldConfirmed]);
}
#[test] fn a_cancelled_hold_is_never_confirmed() {
    let mut d = detector();
    down(&mut d, "RightAlt", 0);
    down(&mut d, "A", 100);
    assert_eq!(d.tick(400), vec![]);
}

// controller.rs
#[test] fn a_confirmed_hold_confirms() { let mut c = hold(); assert_eq!(g(&mut c, G::HoldConfirmed), vec![Action::Confirm]); assert_eq!(c.state(), State::Hold); }
#[test] fn hands_free_confirms() {
    let mut c = c(); assert_eq!(g(&mut c, G::DoubleTap), vec![Action::StartCapture, Action::Confirm, Action::EnsureServer, Action::ShowListening]);
    let mut c = pending(); assert_eq!(g(&mut c, G::DoubleTap), vec![Action::Confirm, Action::EnsureServer, Action::ShowListening]);
    let mut c = hold(); assert_eq!(g(&mut c, G::DoubleTap), vec![Action::Confirm]);
}
#[test] fn stream_end_while_listening_finishes() {
    for mut c in [hold(), toggle()] { assert_eq!(c.handle(Input::StreamEnded), vec![Action::FinishCapture]); assert_eq!(c.state(), State::Transcribing); }
    let mut c = transcribing(); assert_eq!(c.handle(Input::StreamEnded), vec![]);
}
```

Update the existing tests that assert the exact action lists for `DoubleTap` (`double_tap_toggles_on_keeping_the_capture_from_the_second_press` and the Idle double-tap test) to include `Action::Confirm`.

- [ ] **Step 2: Run** `cargo test --lib dictation::gesture dictation::controller` — Expected: FAIL.
- [ ] **Step 3: Implement.** `Tracked` gains `confirmed: bool`; `tick` may return both gestures in one call. Controller transitions: `(Pending|Hold, HoldConfirmed) → (same, [Confirm])` (Pending → Hold with `[EnsureServer, ShowListening, Confirm]` if the overlay tick was missed is not possible since tick orders them, so `Pending` just confirms); DoubleTap transitions gain `Confirm` as above; `(Pending|Hold|Toggle, StreamEnded) → (Transcribing, [FinishCapture])`. In `Dictation::execute`, `Action::Confirm` is handled in Task 7 (add a no-op arm now so it compiles).
- [ ] **Step 4: Run** the same filters — Expected: PASS.
- [ ] **Step 5:** Leave uncommitted.

---

### Task 6: Live frame feed from the dictation capture

**Files:**
- Modify: `backend/recorder/src/dictation/capture.rs` (`run`, `start`, `start_warm`, `from_ring`, `with_ring`)
- Modify: `backend/recorder/src/dictation/mod.rs` (call sites pass `None` for now)

**Interfaces:**
- Produces: `Capture::start(cfg, now, phrases, frames: Option<Sender<Vec<f32>>>, seed)`, `Capture::start_warm(cfg, now, warm, phrases, frames, seed)`, `from_ring(cfg, now, cons, phrases, frames)`: every pumped 20 ms frame (48 kHz mono f32, 960 samples; warm pre-roll first) is sent on `frames`; the sender is dropped when `run` returns (stop, cancel or error).

- [ ] **Step 1: Write the failing test** in `capture.rs`:

```rust
#[test]
fn every_frame_is_handed_out_live_and_the_feed_closes_at_the_end() {
    // from_ring with frames = Some(tx); push 1 s of sine into the producer;
    // wait_for 50 frames on rx (each len 960, samples equal to what was pushed);
    // finish(false) → rx.recv() eventually returns Err(Disconnected).
}
```

- [ ] **Step 2: Run** `cargo test --lib dictation::capture` — Expected: FAIL (arity).
- [ ] **Step 3: Implement:** in `run`'s `on_frame`, `if let Some(tx) = &frames { let _ = tx.send(frame.to_vec()); }` (before segmenting). Update the existing call sites and tests to pass `None`.
- [ ] **Step 4: Run** `cargo test --lib dictation::capture` — Expected: PASS (all capture tests).
- [ ] **Step 5:** Leave uncommitted.

---

### Task 7: `claude_worker` and the dictation glue

**Files:**
- Modify: `backend/recorder/src/dictation/mod.rs`

**Interfaces:**
- Consumes: `SttSocket`, `Recv`, `Transcript`, `Event`, `open` (Tasks 3–4); `Decimator` (Task 3); `Action::Confirm`, `Input::StreamEnded` (Task 5); capture `frames` (Task 6); `claude_auth::{Refresher, resolve_dir}` (Task 2); `DictationEngine::Claude` (Task 1).
- Produces:
  - `WorkerMsg::Dropped(String)` — the stream failed after some text: keep the text, show the message.
  - `struct ClaudeTimings { quiet: Duration, close_max: Duration, keepalive: Duration, token_wait: Duration }` with `ClaudeTimings::REAL` = 1.5 s / 10 s / 8 s / 20 s.
  - `type Opener = Box<dyn FnOnce(Instant, &AtomicBool) -> Result<Box<dyn SttSocket>, String> + Send>` (deadline, cancel).
  - `fn claude_worker(open: Opener, frames: Receiver<Vec<f32>>, confirmed: Arc<AtomicBool>, cancel: Arc<AtomicBool>, tx: Sender<WorkerMsg>, t: ClaudeTimings)`

- [ ] **Step 1: Write the failing worker tests** with a `FakeSocket` (records sent texts/audio bytes in an `Arc<Mutex<Log>>`, plays a scripted queue of `Recv`s, can be told to fail) and fast timings (`quiet` 50 ms, `close_max` 500 ms, `keepalive` 100 ms):

```rust
#[test] fn a_tap_never_connects()                       // cancel set, frames dropped, confirmed false → opener never called, no msgs
#[test] fn finishing_without_confirm_still_connects()   // frames sent then channel dropped (no cancel, confirmed false) → opener called, audio sent, CloseStream sent, Done(Ok(_))
#[test] fn audio_buffered_before_confirm_is_sent_first_in_order() // 5 frames before confirm, 5 after → audio bytes == Decimator over all 10 frames, as i16 LE; first text sent is KeepAlive
#[test] fn endpoints_become_pieces_in_order()           // scripted Text/Endpoint pairs → Piece("one"), Piece("two"); pending text at close → last Piece; Done(Ok(3))
#[test] fn server_error_messages_do_not_end_the_stream() // TranscriptError then text+endpoint → Piece arrives, Done(Ok(1)); no Done(Err)
#[test] fn a_drop_after_text_reports_dropped_not_error() // Piece("one") then recv → Closed before CloseStream → Dropped(msg contains "rest wasn't transcribed")
#[test] fn a_drop_before_any_text_is_an_error()          // Closed before any text → Done(Err(_)), no Dropped
#[test] fn open_failure_is_the_error()                   // opener Err("Not signed in…") → Done(Err("Not signed in…"))
#[test] fn cancel_during_connect_sends_nothing()         // opener sets cancel then returns Ok(fake) → no audio/text sent, socket closed, no msgs
#[test] fn finishes_when_the_server_goes_quiet_or_at_close_max() // after CloseStream: no messages → Done within close_max; a message every 30 ms keeps it open until close_max
#[test] fn keepalive_is_sent_while_streaming()          // frames kept open 350 ms → ≥ 3 KeepAlive texts
```

Also a `Dictation`-level test is not practical (Win32); instead test the pure helper below.

```rust
#[test] fn after_a_drop_the_collected_text_is_kept() {
    // fn ending(pieces: &[String], live_pasted: bool) -> Input   (extract from the Done(Ok) arm)
    assert_eq!(ending(&["a".into(), "b".into()], false), Input::TranscriptReady("a b".into()));
    assert_eq!(ending(&[], true), Input::Finished);
}
```

- [ ] **Step 2: Run** `cargo test --lib dictation::tests` — Expected: FAIL.
- [ ] **Step 3: Implement `claude_worker`:**
  1. Wait: loop `frames.recv_timeout(20 ms)` buffering frames; exit silently if `cancel`; proceed when `confirmed` or the channel disconnected (a finish).
  2. `open(Instant::now() + t.token_wait, &cancel)`; Err → `Done(Err(e))`; after Ok, if `cancel` → `close()`, return.
  3. Send `{"type":"KeepAlive"}`, then each buffered frame through one `Decimator` → `send_audio(i16 LE bytes)`.
  4. Loop: drain frames (`try_recv`) → send; `recv()` → `Text` into `Transcript` (`Phrase` → `Piece`, count it; `ServerError` → `tracing::warn!` only); KeepAlive every `t.keepalive`; `cancel` → close, return silently.
  5. Frames disconnected → send `{"type":"CloseStream"}`, `Phase(Phase::Transcribing)`; keep receiving until `quiet` since the last message (or since closing) or `close_max` since closing; then `finish()` pending → `Piece`; `close()`; `Done(Ok(n))`.
  6. `Recv::Closed` or an Err from recv/send before step 5's close: pieces so far > 0 (or pending text, emitted first) → `Dropped("The connection to Claude dropped; the rest wasn't transcribed.")`, else `Done(Err(<"The connection to Claude dropped." + detail>))`. After `CloseStream`, `Closed` simply ends step 5.
  7. Log: connect ms, audio seconds sent, phrase count, how it ended. No text, no token.
- [ ] **Step 4: Wire it into `Dictation`:**
  - Fields: `confirmed: Option<Arc<AtomicBool>>`, `refresher: claude_auth::Refresher`; helper `fn uses_claude(&self) -> bool`.
  - `new` / `apply_config`: when engine is Claude, `refresher.poke(resolve_dir(&cfg.claude))`. In `poll`, on `Gesture::Pressed` (in `on_gesture`) poke too.
  - `StartCapture`: for Claude, no `phrases` sender; a `frames` channel goes to the capture; `confirmed = Arc::new(false)`; spawn `"dictation-claude"` with `open = move |deadline, cancel| claude_stt::open(&dir, deadline, cancel)` and `ClaudeTimings::REAL`.
  - `Action::Confirm` → set `confirmed` true (no-op for other engines).
  - `ensure_server`: skip for Claude (as for API). `finish()`: for Claude never set `fallback` and show `Phase::Transcribing`; `Done(Ok(0))` with no fallback ends as `TranscriptReady("")`.
  - `poll`: `WorkerMsg::Dropped(msg)` → push `msg` to notices, `self.work = None`; if a capture is running → queue `Input::StreamEnded` and remember `stream_dropped = true` so `finish()` pushes `ending(..)` instead of spawning work; else queue `ending(&pieces, live_pasted)`. Use `ending()` in the existing `Done(Ok(_))` arm too.
- [ ] **Step 5: Run** `cargo test --lib` — Expected: PASS (whole lib).
- [ ] **Step 6:** Leave uncommitted.

---

### Task 8: Web API and Settings UI

**Files:**
- Modify: `backend/recorder/src/web_api/mod.rs` (routes `claude`, `claude/test`; tests)
- Modify: `frontend/src/lib/api.ts`, `frontend/src/lib/settingsTabs.ts` (+ `settingsTabs.test.ts`), `frontend/src/routes/Settings.svelte`

**Interfaces:**
- Consumes: `claude_stt::test`, `claude_auth::resolve_dir` (Tasks 2, 4); `Config.claude` (Task 1).
- Produces: `GET /api/claude` → `{ "default_dir": "<resolved with an empty config_dir>" }`; `POST /api/claude/test` body `{ "config_dir": "..." }` → `{ ok, text }`. Neither is added to `server::ROUTES` (window only). TS: `export type ClaudeVoice = { config_dir: string }`, `Config.claude: ClaudeVoice`, `DictationEngine = 'local' | 'api' | 'claude'`, `local.claudeInfo(): Promise<{ default_dir: string }>`, `local.claudeTest(c: ClaudeVoice): Promise<{ ok: boolean; text: string }>`.

- [ ] **Step 1: Write the failing tests:**

```rust
// web_api/mod.rs
#[test] fn claude_test_without_a_sign_in_fails_without_a_token_in_the_reply() {
    let host = FakeHost::new();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"sk-ant-secret","expiresAt":1}}"#).unwrap();
    // expired token + no claude on a test PATH is fine either way: the assertion is about the reply
    let body = format!(r#"{{"config_dir":{}}}"#, serde_json::to_string(dir.path()).unwrap());
    let r = handle(&host, &req("POST", &format!("{BASE}/api/claude/test"), &body));
    assert!(!String::from_utf8_lossy(r.body()).contains("sk-ant-secret"));
}
#[test] fn claude_info_gives_the_default_folder() { /* GET → default_dir non-empty */ }
#[test] fn the_tray_server_does_not_route_claude() { assert!(!crate::web_api::server::ROUTES.iter().any(|r| r.starts_with("claude"))); }
```

If the first test would run the real `claude` CLI (refresh path), make `claude_stt::test` check `usable(.., 60_000)` first and report "The Claude sign-in has expired; dictation will refresh it, or run `claude` once." without refreshing — Test then never spawns the CLI and never blocks.

```ts
// settingsTabs.test.ts
it('marks the Transcription tab dirty when the Claude folder changes', () => {
  expect(dirtyTabs({ claude: { config_dir: '' } }, { claude: { config_dir: 'C:\\x' } })).toEqual(new Set(['transcription']))
})
```

- [ ] **Step 2: Run** `cargo test --lib web_api` and `cd frontend; npm test` — Expected: FAIL.
- [ ] **Step 3: Implement the routes** and `TAB_OF.claude = 'transcription'`.
- [ ] **Step 4: Implement the UI** in `Settings.svelte`:
  - `DICTATION_ENGINES` gains `{ value: 'claude', label: 'Claude' }`. Help for `claude`: "Your speech is streamed to Claude while you talk; each phrase is typed as Claude finishes it (hands-free), or all at once when you let go."
  - "Paste the text" shows when `engine !== 'api'`; "Shortest phrase" shows when `engine !== 'claude'`.
  - Bottom hint for `claude`: "Dictation uses your Claude subscription (Transcription tab → Claude subscription)."
  - Transcription tab, new `Card` after Speech API: title "Claude subscription", description "Uses the Claude Code sign-in in this folder for dictation. Not an official API: it may stop working. Audio goes to Anthropic."; `Field` "Claude Code folder" (help: "Paste the folder that holds .credentials.json, e.g. C:\Users\you\.claude. Empty = the default."), input bound to `form.claude.config_dir` with `placeholder` = `default_dir` from `local.claudeInfo()` (loaded on mount); a "Test" button + result span, same pattern as `testSpeech`.
- [ ] **Step 5: Run** `cargo test --lib`, `cd frontend; npm test; npm run check` — Expected: PASS, check 0 errors / 0 warnings.
- [ ] **Step 6:** Leave uncommitted.

---

### Task 9: Docs and end-to-end verification

**Files:**
- Modify: `README.md` (dictation section: the Claude engine, the folder, the unofficial-API note)
- Modify: `CLAUDE.md` (file table rows for `src/claude_auth.rs`, `src/dictation/claude_stt.rs`; `[claude]` and `engine = "claude"` in Config; web API routes; Known open issues: "Claude dictation uses Claude Code's unofficial `/voice` endpoint with the subscription token; it may break or be refused")

- [ ] **Step 1: Update both docs** as listed.
- [ ] **Step 2: Full checks:** `cd backend/recorder; cargo test --lib` → all pass; `cd frontend; npm test; npm run check` → pass, 0/0.
- [ ] **Step 3: Live socket check:** `$env:AUDCAP_TEST_CLAUDE_DIR="$env:USERPROFILE\.claude-akash"; cargo test --lib live_ -- --ignored claude` → PASS.
- [ ] **Step 4: Add and run an `#[ignore]` end-to-end worker test** `live_claude_worker_transcribes_a_wav`: feed the WAV used by `phrases_of_a_wav_are_transcribed_while_it_plays` through `claude_worker` with the real `open` at real-time pace, `confirmed = true` → at least one non-empty `Piece`, `Done(Ok(n>0))`. Expected: PASS.
- [ ] **Step 5: Build** `.\build.ps1 -Dev` → success. Manual check by the user (not a second tray): set engine Claude + folder in Settings, Test shows "Signed in", hold Right Alt and dictate into Notepad; hands-free double-tap; Esc mid-dictation; a Right Alt tap opens no socket (log has no "claude connect").
- [ ] **Step 6:** Leave uncommitted; report which checks ran and which are left to the user.
