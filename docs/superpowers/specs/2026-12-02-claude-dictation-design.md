# Dictation through a Claude subscription — design

Date: 2026-12-02. Status: draft for approval.

## Intent

Let dictation use the user's **Claude subscription** (the Claude Code sign-in) for speech-to-text, as a third
dictation engine next to **Local** (the transcriber) and **Speech API**. The user pastes the path of a Claude Code
folder (e.g. `C:\Users\<me>\.claude-akash`); AudCap uses that folder's sign-in. Reference implementation:
`C:\Drive\Vault\momo-friend\app\SpeechToText\ClaudeSpeechToText.cs` (the socket) and `app\Core\ClaudeAuth.cs`
(token read + refresh).

## Goals

- Dictation engine **Claude**: hold or double-tap the key, speak, text is pasted — same keys, overlay, paste
  modes, keep-audio and warm-mic behaviour as today.
- Live streaming: one WebSocket per dictation, the mic audio streamed while the user talks; the server decides
  where phrases end.
- A **Claude subscription** card on the Settings **Transcription** tab: the folder field and a **Test** button.
- Works with any Claude Code folder (custom `CLAUDE_CONFIG_DIR` folders included).

## Non-goals

- **Meetings stay as they are** (local transcriber / speech API). No Claude option on the Recordings page.
- No model / reasoning choice and no Claude post-processing (`claude -p` rewrites): speech-to-text only.
- No signing in from AudCap: the user signs in with Claude Code itself; AudCap only reads the folder.

## Anti-goals (failure even if it "works")

- The OAuth token appears anywhere outside the request header: logs, `config.toml`, a web API reply (window
  protocol or the tray's loopback server on 8766), an error message or a toast.
- Dictated text written to logs (today's logs record durations, not words; keep it so).
- A WebSocket opened for a key tap that is not a dictation (Right Alt used for AltGr, Ctrl+… shortcuts).
- The Local and Speech API engines behave differently than before.

## Constraints and known risks (accepted by the user)

- The endpoint `wss://api.anthropic.com/api/ws/speech_to_text/voice_stream` is **not a public API**: no docs,
  no stability promise, no published limits. AudCap must fail cleanly (toast, nothing pasted) when it changes.
- Using a subscription token outside Claude Code may conflict with Anthropic's consumer terms; requests sent
  with Claude Code's headers may be refused or flagged. The user accepted this for dictation only.
- Rust app rules (CLAUDE.md): pure, unit-tested logic; `cargo test --lib`; hardware/network tests `#[ignore]`;
  never commit; no second tray for tests. Frontend: pure `lib/*.ts` with Vitest, `npm run check` at 0.

## Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | One socket per dictation, mic streamed live (MoMo / Claude Code `/voice` style) | Lowest latency, the server hears whole sentences, one connection per dictation (closest to normal `/voice` use). New plumbing: a live frame feed from the capture and an end-of-stream rule. |
| B | One socket per phrase, cut by AudCap's segmenter (like `api_stream_worker`) | Least new code; ~0.3 s connect per phrase, no context across phrases, many more connections. |
| C | (meetings) one long socket per channel | Out of scope now (meetings excluded). |

The user picked **A**.

## Design

### Config

New section, mirroring `[speech_api]`:

```toml
[claude]
# Claude Code folder whose sign-in is used; empty = $CLAUDE_CONFIG_DIR of the tray, else %USERPROFILE%\.claude
config_dir = ""
```

`[dictation] engine` gains `"claude"` (`DictationEngine::Claude`). Sanitizing trims `config_dir`. Unknown or
old configs keep parsing (serde defaults). `GET/PUT /api/config` carries it like the rest.

### Sign-in: `src/claude_auth.rs` (new)

- `resolve_dir(cfg) -> PathBuf`: config value, else `CLAUDE_CONFIG_DIR`, else `%USERPROFILE%\.claude`.
- **Pure** `parse_credentials(json) -> Option<Credentials { access_token, expires_at, subscription_type }>`
  from `<dir>\.credentials.json` → `claudeAiOauth.{accessToken, expiresAt (ms), subscriptionType}`.
- `access_token(dir, force_refresh) -> Result<String, AuthError>`: read the file; if missing / expiring within
  5 min / `force_refresh`, refresh then read again. Refresh = run the Claude Code CLI hidden
  (`CREATE_NO_WINDOW`) with `CLAUDE_CONFIG_DIR=<dir>`: `claude auth status`, and if still not valid
  `claude -p "Reply with just: ok" --model haiku` (as `ClaudeAuth.cs`; a real request forces a refresh).
  One refresh at a time across both processes (a named mutex, e.g. `Local\AudCap.ClaudeRefresh`, since the
  window's Test and the tray can both refresh).
- **Refresh ahead** *(builder check, my call)*: `claude -p` is a full Claude Code run (plugins, MCP servers, hooks)
  that can take tens of seconds, so it must not sit on the key-press path when avoidable. While engine = claude,
  the tray checks the token on a background thread at start, on config change, and on every key `Pressed` (reading
  the file opens no socket); when it expires within 15 min it refreshes then. After a failed background refresh
  it waits 5 min before the next background try; a dictation always may try.
- **Wait limit:** a dictation waits at most 20 s for a token (refresh included); past that it fails with the
  "Not signed in…" / "Couldn't refresh the Claude sign-in" toast. Releasing the key while waiting keeps the
  buffered audio and streams it once connected (within the limit); Esc cancels. Refresh CLI calls time out at
  30 s (`auth status`) and 90 s (`-p`) — the background refresher may use the full time.
- Finding `claude`: `claude.exe` / `claude.cmd` on `PATH`, then `%USERPROFILE%\.local\bin\claude.exe`. Not found →
  a clear error ("Claude Code isn't installed or not on PATH").
- `plan_name(subscription_type)` → "Claude Pro" / "Claude Max" / … for the Test result.
- The token never leaves this module except into the `Authorization` header.

### The socket: `src/dictation/claude_stt.rs` (new)

- `tungstenite` (sync, blocking; rustls — the crate already links `rustls` 0.23 and `webpki-roots` through
  `ureq`, reuse those features). Connect to
  `wss://api.anthropic.com/api/ws/speech_to_text/voice_stream?encoding=linear16&sample_rate=16000&channels=1&endpointing_ms=300&utterance_end_ms=1000&use_conversation_engine=true`
  with headers `Authorization: Bearer <token>`, `x-app: cli`, `User-Agent: claude-cli/audcap (external, cli)`.
- After connecting: send `{"type":"KeepAlive"}`, then audio as binary frames (16-bit LE mono 16 kHz), a
  KeepAlive every 8 s, and `{"type":"CloseStream"}` at the end.
- **Pure** `Transcript` assembler fed with server text messages:
  `TranscriptText`/`TranscriptInterim` → replace pending text; `TranscriptEndpoint` → emit pending as a finished
  phrase; `TranscriptError`/`error` → error (`description` / `message` / `error_code`); unknown types ignored;
  bad JSON ignored. `finish()` emits what is pending.
- **Pure** `diagnose(status) -> String`: 401/403 "Not signed in to Claude Code in <folder>. Run `claude` there and
  sign in.", 429 "Claude's speech-to-text is busy; try again in a moment.", ≥500 "… isn't answering", 0 "No
  connection to Claude's speech-to-text.", else "refused the connection (HTTP n)". A 401 at connect forces one
  token refresh and one retry before reporting.
- `test(dir) -> {ok, text}`: get a token, connect, close; `ok` text = "Signed in (Claude Max)". Used by the
  Settings Test button.

### Audio feed

- 48 kHz mono f32 → 16 kHz i16: a **pure, stateful** `Decimator` (the 63-tap FIR of `audio::extract::decimate`,
  history kept across calls so chunked input gives the same output as one call — unit-tested). Share the filter
  coefficients with `extract.rs` rather than copy them.
- `capture::run` gets an optional live frame sender (alongside `phrases`): every 20 ms frame (pre-roll from the
  warm mic first) is sent as it is pumped; the channel closes when the capture stops. The segmenter keeps running
  (noise floor for the next dictation, overlay unchanged); for the Claude engine no `phrases` sender is passed.
  The Opus clip is still written, so `keep_audio` works as today.

### Dictation glue (`dictation/mod.rs`)

- `claude_worker(dir, frames, confirmed, cancel, tx)` thread, spawned on `StartCapture` when the engine is Claude:
  1. Buffer frames until the press is **confirmed** as a dictation (an `AtomicBool`); cancelled before that → exit
     silently, no socket. *(Builder check, my call.)* `ShowListening` (150 ms) is too early: taps of 150–299 ms and
     AltGr/Ctrl holds also get it. Confirmed = the hold reaches `HOLD_MS` (300 ms; needs a "hold confirmed"
     signal from `gesture`/`controller`, which today only knows it at release), or `DoubleTap` (hands-free), or
     `FinishCapture` (a release that was never shown). Accepted residue: an AltGr/Ctrl hold longer than 300 ms
     opens a socket that `Cancelled` closes at once (≤ the held time of audio sent, nothing pasted).
  2. Get the token (see the wait limit below) and connect (overlay stays "listening"; while connecting, frames
     keep buffering and are sent first once connected).
  3. Stream frames as they arrive; each finished phrase → `WorkerMsg::Piece(text)` (the existing code pastes it
     live in hands-free `live` mode, else collects it).
  4. Frame channel closed (key released / stopped) → send `CloseStream`, show `Phase::Transcribing`, and finish
     when the server has been quiet for 1.5 s after the last message, or at most 10 s after closing → pending
     text as the last piece, `Done(Ok(n))`.
  5. Errors *(builder check, my call)*: a server `TranscriptError`/`error` message is **logged and the stream
     goes on** (as MoMo does; the protocol is undocumented and such messages may be non-fatal). Failure = connect
     failure, or the socket closing/breaking before AudCap closed it. A failure before any text → `Done(Err)`
     (existing toast + overlay error path). A failure after some text → that text is still pasted (hold-to-talk
     and `end` mode included; it is not discarded by `cancel_work`) plus a toast "The connection to Claude dropped;
     the rest wasn't transcribed." The audio is kept as today when `keep_audio`. Cancel (Esc) → close the socket,
     send nothing more, paste nothing.
- No fallback clip for Claude (the server heard everything): `Done(Ok(0))` ends as an empty dictation.
- `ensure_server` does not start the local transcriber for Claude (as for Speech API).
- Log: connect time, audio seconds, phrases count, close reason — never text or token.

### Web API and UI

- `POST /api/claude/test` (body `{config_dir}`) → `{ok, text}`; window only (not in the tray server's `ROUTES`).
  `GET/PUT /api/config` already carries `[claude]`.
- Settings → **Transcription** tab: a **Claude subscription** card: "Claude Code folder" field (placeholder =
  resolved default), hint "Uses the Claude Code sign-in in this folder for dictation. Not an official API: it may
  stop working. Audio goes to Anthropic.", **Test** button with the result text.
- Settings → **Dictation**: "Transcribe with" gets **Claude**; its help text: "Your speech is streamed to Claude
  while you talk; each phrase is typed as Claude finishes it (hands-free), or all at once when you let go."
  The paste-mode field shows for Claude as for Local. `min_phrase_secs` / speech margin stay visible (they still
  drive the overlay / noise floor) — builder may hide `min_phrase_secs` for Claude since it no longer cuts
  phrases.
- `Config` type in `lib/api.ts` gains `claude: { config_dir: string }` and `'claude'` in the engine union.

### Tests

- Rust unit: config (`engine = "claude"`, `[claude]` default and trim), `parse_credentials` (valid, missing
  fields, expired, non-JSON), `plan_name`, `Transcript` assembler (interim replace, endpoint emit, error, unknown
  type, finish), `diagnose`, `Decimator` (chunked == whole, tone pass/stop), web API `claude/test` reply carries
  no token (fake host), claude worker with a fake socket trait: tap not confirmed → no connect; cancel → nothing
  sent after; frames close → CloseStream then Done.
- `#[ignore]` live: connect with a real folder (`AUDCAP_TEST_CLAUDE_DIR`), stream a known WAV, expect words.
- Vitest: any new pure helper in `lib/` (e.g. engine help text / options).
- Docs: README (user-facing), CLAUDE.md (file table, config, known issues: unofficial endpoint).

## Left to the builder

Exact module boundaries (a socket trait for tests is suggested), names, how the worker's quiet-timer is
structured, the Test button's wording, and whether to hide `min_phrase_secs` for Claude.
