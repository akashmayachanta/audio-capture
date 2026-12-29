# AudCap architecture

Reference for the code layout, file roles, output, and config. `CLAUDE.md` points here.

## Layout

```
frontend/               Svelte 5 + TypeScript + Tailwind CSS v4 (Vite) -> frontend/dist
backend/recorder/       Rust crate -> audcap.exe (Cargo.toml, build.rs, src/, assets/)
backend/transcriber/    optional transcription API (Python, uv)
.cargo/config.toml      stays at the repo root (cargo finds it from backend/recorder)
build.ps1               npm build, then cargo build in backend/recorder
```

## Run modes (one exe)

- `audcap.exe` — tray process (default). Single instance via the
  `Local\AudCap.Tray` mutex. Never loads the GUI stack.
- `audcap.exe --settings` / `--recordings` — the window (separate short-lived
  process, `Local\AudCap.Settings` mutex): tao + wry (WebView2) showing the
  Svelte app at `http://audcap.localhost/#/settings` or `#/recordings`. Opens
  maximised (1100×720 is the restored size), hidden until the page posts
  `ready` over wry IPC after mounting (`main.ts`; at most 3 s). The window and
  WebView backgrounds are the page's `--bg` (dark/light from the Windows app
  mode), so the frames before WebView2 presents are not white.
  Both pages stay mounted (tabs only hide them). Navigation, new windows and
  file drops can't leave the app origin. WebView2 data in
  `%LOCALAPPDATA%\AudCap\webview`; logs go to `logs\audcap-window.*.log`. For live checks set
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` and drive
  it over CDP (PrintWindow can't capture WebView2).
- `audcap.exe --record-test [secs] [out.opus]` — capture spike without the tray.

## Architecture

```
mic capture thread ─┐
                    ├─ ring buffers ─▶ engine thread (mixer → session/encoder) ─▶ .opus.part
loopback thread ────┘
mic-usage detector (2 s) ─┐
tray menu / hotkeys ──────┼─▶ app loop (Win32 message pump) ─▶ controller ─▶ actions ─▶ recorder
config watcher / power / ─┘
device-change events

Raw Input keys ─▶ dictation gesture ─▶ dictation controller ─▶ capture thread ─▶ clip on disk
                  (polled from the app loop; overlay = Win32 layered window)  └─ phrases (cut at pauses) ─▶ stream thread ─▶ POST /api/dictate per phrase ─▶ paste thread

window process: WebView2 page ──audcap:// custom protocol──▶ web_api (config, devices, recordings, audio, transcripts)
tray process: web_api::server on 127.0.0.1:8766 ──▶ web_api (recordings, audio, transcripts, start transcriber) ◀── daily-driver backend
                              └──fetch 127.0.0.1:8765──────▶ transcriber API (jobs, models), optional
```

Paths below are under `backend/recorder/`.

| File | Role |
| ------ | ------ |
| `src/main.rs` | arg dispatch, file logging, single-instance mutex |
| `src/app.rs` | tray process loop: drains menu/hotkey/detector/device/power events, feeds the controller, executes actions, config hot-reload, toasts |
| `src/controller.rs` | **pure** state machine `Idle / Armed / Recording / Paused`; auto rules (grace timer, min duration for auto sessions) |
| `src/recorder.rs` | one recording: capture streams + engine thread; split/pause/marker/stop commands |
| `src/session.rs` | file lifecycle: `.opus.part`/`.json.part` → rename on close, sidecar JSON, crash recovery of leftover `.part` files |
| `src/audio/capture.rs` | WASAPI shared-mode polling capture (mic = capture endpoint, system = render endpoint loopback); autoconvert to 48 kHz mono f32; silence-fills real stalls only; reopens on failure/restart |
| `src/audio/mixer.rs` | 20 ms frames; mic is master clock; system audio jitter buffer with drift correction; L = mic, R = system |
| `src/audio/convert.rs` | fallback decode/downmix/resample (rubato) when a driver refuses autoconvert |
| `src/audio/device.rs` | endpoint lookup (falls back to default if chosen mic is not active), default-device change watcher |
| `src/encode/opus_ogg.rs` | libopus multistream encoder (2 uncoupled mono streams, mapping family 1; mono = family 0) + Ogg writer, page flush every 1 s |
| `src/detect/mic_usage.rs` | polls `HKCU\…\CapabilityAccessManager\ConsentStore\microphone`; in use = `LastUsedTimeStart > 0 && LastUsedTimeStop == 0`; excludes our own exe |
| `src/tray.rs`, `src/hotkeys.rs` | tray icon/menu (`tray-icon`/`muda`; menu on right-click only, left double-click opens Recordings), global hotkeys; `[hotkeys] dictation` (default `ctrl+alt+D`) gives `MenuCommand::Dictate` (hotkey only, no tray item); **Dictation service** / **Transcription service** submenus (`ServicePicker`, items from `connections::tray_choices`, ticked = in use) set `dictation.service` / `transcription.service` and save the config |
| `src/icon.rs` | the AudCap mark (rounded square + white wave bars), dependency-free; tray (state colours), window icon, and `build.rs` (exe icon, via `#[path]`); the header SVG in `App.svelte` copies it |
| `src/transcriber.rs` | `find_dir` (config `transcriber_dir`, else `transcriber/` or `backend/transcriber/` up from the exe); `Launcher` spawns `uv run python -m app` hidden (log `logs/transcriber.log`), `status()` = running / exit code + log tail |
| `src/config.rs` | `config.toml` (serde defaults, sanitizing, mtime watcher); `parse` runs the migration for old files |
| `src/connections.rs` | **pure** speech services: `Connection` (`kind()`, `caps()`: http = recordings + dictation, ws/claude = dictation, llm (summaries only) and unknown = nothing; `problem()` = the user-facing reason it can't be used), `dictation_route` (→ `Local`/`Http`/`Ws`/`Claude`, the one place dictation picks its server), `recordings_route`, `summary_connection` (the `llm` one `[summary] service` names, or why not), `speech_connection` (the http one `/api/speech/*` uses: the Transcription service, else the first http one), `tray_choices` (the tray's service submenus, as `choices` in `connections.ts`; `&` doubled for Windows menus) |
| `src/config_migrate.rs` | **pure** old config → connections + services (see Config) |
| `src/window.rs` | the window: tao event loop, wry WebView, async `audcap` custom protocol → `web_api::handle` on a thread per request; `WindowHost` (devices on an MTA thread, rfd folder picker, Explorer); message box if WebView2 fails |
| `src/web_api/mod.rs` | **pure** router `handle(&dyn Host, &Request) -> Response`: `GET/PUT /api/config` (sanitized save, `{config, known_apps}`), `GET /api/devices`, `GET /api/recordings` (`{output_dir, recordings}`), `GET /api/transcript?id=` (raw `.md`; `PUT` writes it, `DELETE` removes it, the recording stays), `GET /api/pcm?id=&ch=&start=&secs=` (WAV piece, ≤ 900 s), `GET /api/peaks?id=&n=` (`audio::peaks`, `{secs, channels}`, n ≤ 4000, default 1000; window only, not in `ROUTES`), `/api/speech/settings` (GET/PUT the `speech_connection` as `{base_url, api_key, model, language, configured}`; PUT edits it in place or adds `speech-api`, never changes a service), `POST /api/speech/test` (body = a `Connection`, no `kind` = http; by kind: `speech_api::test` / `ws_stt::test` / `claude_stt::test`; `{ok, message, latency_ms, text}`), `/api/speech/{jobs,transcribe,cancel}` (`jobs` adds `uses`/`name`/`problem` from `recordings_route`) (`Host::speech_jobs`, else `Host::forward_speech`), `DELETE /api/recording?id=` (`.opus` + sidecar + `.md`), `POST /api/trim` `{id, start, end, speaker?}` (`trim::trim_files`; with `speaker` `me`/`others`: `trim::trim_speaker_files`; window only, not in `server.rs` `ROUTES`; bad range = 400), `GET /api/audio?id=` (Range → 206, open-ended capped at 2 MiB, bad → 416), `POST /api/open-folder`, `POST /api/pick-folder`, `GET /api/transcriber` (launch status + `dir`), `POST /api/transcriber/start`, `POST /api/detect-key` (waits 5 s for a key → `{key: {id, name}}` or `{key: null}`; Esc = null), `/api/mic-test` (POST `{device, noise_margin_db}` starts, GET `{test: MicView|null}`, DELETE stops; `Host::mic_test_*`, window only); other paths → assets |
| `src/web_api/files.rs` | id (path relative to `output_dir`, `/`-separated) → `.opus` inside the root only; `parse_range`; `speakers` from the sidecar channel map; `RecordingJson` |
| `src/web_api/server.rs` | loopback HTTP in the **tray** process (also `forward`: the window's client for it) on `127.0.0.1:<web_port>` (default 8766, 0 = off; read at tray start) for other local apps (daily-driver's Recordings page): hand-written HTTP/1.1, one request per connection, thread each; `route` = Host-header check (DNS rebinding) + `ROUTES` allow-list (`recordings`, `transcript`, `recording`, `audio`, `pcm`, `transcriber`, `transcriber/start`, `speech/*`) → `web_api::handle` with `ServerHost` (config + its own transcriber `Launcher`; desktop actions are no-ops); `read_request`/`encode` are pure |
| `src/speech_api.rs` | transcription through an OpenAI-compatible API (an http connection's `SpeechApi`, `ureq`): `Jobs` (queue + one worker thread, lives in the tray's `ServerHost`; the window forwards `/api/speech/{jobs,transcribe,cancel}` to the tray with `server::forward`), `run` first asks `{base without /v1}/health` (unreachable = error, no retry): a Whisper Max server (`"meetings": true`) gets `run_meeting` (the whole `.opus` to `POST /v1/meetings` with title/recording id/channels stereo|me|others/started, polls `GET /v1/meetings/{id}` every 2 s into the job's phase + progress, writes the `.md` from its segments (labels Me / Others, or Speaker for one channel) plus `Speakers` and (non-English only) `Languages` header fields, then `DELETE`s the job; cancel and a failed job also `DELETE`); any other API gets `run_pieces` (per speaker: 10-min `audio::extract` pieces, each sent as ≤ 2-min parts cut at the quietest frame of their last 20 s (`parts_at_pauses`, so the progress moves; measured: same server time as one 10-min request), silent ones skipped, `verbose_json` segments, falls back to `json` + 30-s slices when the model rejects it); the office speech service (`/health` `"service": "speech-service"`) is also sent `extra_params` `{"without_timestamps":true}`, because its Whisper can lose the end of the speech with timestamps on (segments are then about one per chunk); both write `.md` temp + rename, with a `Transcription time` header field (Transcribe click → written; the window shows it as "Took m:ss"); `Line` = (start, label as shown, text), pure `multipart`, `parse_reply` (drops `no_speech_prob` ≥ 0.8), `error_message`, `to_markdown` (transcriber layout); `test` = 1 s of silence; `dictate` = one dictation clip → text (whole clip, silent = "" unsent) |
| `src/summary.rs` | summaries through an `llm` connection (`POST {base_url}/chat/completions`, `stream` on the connection = server-sent events, the answer so far written to `<summary>.md.tmp`, which `GET summary?partial=1` serves and the window polls; a plain JSON reply is still accepted; 10 min timeout; the connection's `thinking` on/off = `reasoning_effort` `high`/`none`, else the field is left out; Ollama ignores `think` here): system message = `prompts::system` (read per request), user message = details (subject, attendees, absent, date, which channels) + the transcript below its `---`; drops a leading `<think>` part; writes `prompts::summary_ext`; `test` for the Services tab. Runs in the window's request thread (`GET/POST /api/summary` in `web_api`, not in the tray's `ROUTES`), so closing the window ends it |
| `src/prompts.rs` | the summary prompts: each is `<output_dir>/summary-prompts/<id>.md` (`# <name>`, then the text). `seed` writes the four defaults (`assets/summary-prompts/`: `minutes` = fallback, `minutes-short`, `client`, `interview`) once, marked by `.seeded`, so a deleted one stays deleted; it runs at tray start, on listing and on Open folder. Own ids made in Settings start with `my-`. `base.md` in the same folder (how to read a transcript, rules, "Check before sending") goes before each; it is written whenever missing and is not a prompt. `reset` rewrites a default; `delete` removes the file. `summary_ext`: `email` (a former default) = `.summary.md`, else `.summary.<id>.md` |
| `src/trim.rs` | **pure** trim to `[start, end)`: `trim_ogg` copies packets (no re-encode) from 80 ms before `start`, new pre-skip absorbs the lead-in, final granule cuts at `end` (RFC 7845 §4.2/§4.4); `trim_meta` (markers/pauses dropped or shifted, wall-clock start/end moved by the cut audio plus its pauses); `trim_transcript` (lines starting outside dropped, rest re-timed, `Duration` rewritten); `trim_files` writes `*.trim` temps, renames `.opus` first (`rewrite`). One speaker: `silence_ogg` swaps that stream's sub-packet for encoded silence in packets wholly outside the range (other stream and page layout byte for byte, length kept), `speaker_transcript` drops that speaker's lines outside, sidecar untouched (`trim_speaker_files`); stereo files only. At least 1 s is kept. Note: `extract`'s `total_secs` counts whole packets, so it ignores an end trim; Chromium's `<audio>` duration includes the pre-skip (~87 ms long after a start trim) |
| `src/audio/peaks.rs` | waveform: per-channel max |sample| in `n` equal buckets; decodes at 8 kHz in runs of packets on every core (80 ms lead-in each): 2 h ≈ 5 s |
| `src/audio/opus_packet.rs` | **pure** multistream packet surgery (RFC 6716 App. B): `self_delimited_len`, `split` into per-stream sub-packets, `to_self_delimited` (code 0) |
| `src/audio/extract.rs` | one channel of a recording as 16 kHz mono WAV for a time window: Ogg packets before it only counted (`opus_packet_get_nb_samples`), 80 ms pre-roll, libopus multistream decode, 63-tap FIR + ÷3 decimation; `X-Audio-Secs` total |
| `src/web_api/assets.rs` | embedded `frontend/dist` (`include_dir!`), content types |
| `src/recordings.rs` | listing `output_dir` with sidecars and `.md` presence; skips the top-level `dictation/` folder (`DICTATION_DIR`, `is_dictation_root`) |
| `src/autostart.rs` | HKCU `Run` key (path of the running tray exe) |
| `src/power.rs` | suspend/resume notifications (closes recording before sleep) |
| `src/dictation/mod.rs` | `Dictation`: owns everything below at runtime; `poll(now)` (called from the app loop) drains keys → gesture → controller, executes actions, returns toast texts; `apply_config` on hot-reload; auto-starts the speech service, never stops it. Streaming: `stream_worker` transcribes each phrase while the user still talks (in order, one request at a time); `paste_mode` `live` pastes each phrase as it arrives in hands-free mode only (hold-to-talk always pastes on release: the held key would corrupt Ctrl+V), `end` pastes everything at the end; if no phrase was found the whole clip is sent (`clip_worker`); an http service: no speech service; with `api_phrases` (default) `api_stream_worker` sends each phrase to `speech_api::dictate_phrase` with one `audcap_session` id per dictation (a Whisper Max server groups them into one review item), else `api_worker` sends the whole clip on release; one paste thread keeps the order. ws services (the office speech service) and Claude share `socket_worker` (generic over `StreamProto`; `SocketTimings::{REAL, WS}`: WS waits up to 15 s for the server to close after `session_end`, so the last utterances are not lost); `finish_stream` ends a stream. `route()` = `connections::dictation_route(connections, dictation.service)` picks the path (an error, e.g. a deleted service or a missing address, fails the dictation with a toast, no silent fallback). `uses_warm_mic` = mic source only. `shortcut()` (`shortcut_inputs`) = the `Dictate` hotkey acts as a double-tap: idle → hands-free, hold → hands-free, hands-free → stop; disabled → nothing |
| `src/dictation/ws_stt.rs` | WebSocket client for the office speech service: pure `ws_url` (`ws://`/`wss://` as is; old `http://`→ws, `https://`→wss with TLS, strips a trailing `/v1`, appends `/v1/audio/transcriptions/ws?model=&language=` (each only when non-empty)), `Utterances` (`StreamProto`: init `{"type":"init","chunk_ms":200}` as the first, text, message; `utterance` → phrase, `error` → server error; close = `{"type":"session_end"}`), `open` (key sent as `Authorization: Bearer` + `X-API-Key`, never logged; 401/403 → "The speech server refused the API key."), `test` (waits ≤ 60 s for `ready`), pure `host_port` |
| `src/dictation/keys.rs` | **pure** `KeyId` (`RightAlt`, `F13`, `vk:0xNN`): parse / from Raw Input / display name; drops the fake AltGr Ctrl and VK 0xFF |
| `src/dictation/gesture.rs` | **pure** hold / tap / double-tap detector (hold ≥ 300 ms, overlay after 150 ms, double-tap gap ≤ 400 ms; another key cancels) |
| `src/dictation/controller.rs` | **pure** dictation state machine (idle / hold / toggle / transcribing) → actions |
| `src/dictation/segmenter.rs` | **pure** phrase cutter on 20 ms frames: a phrase ends after 0.6 s of silence (0.2 s padding kept), or at 15 s at the quietest frame of the last 3 s; `flush` gives the tail; `level_of`. `with_min_phrase` (`[dictation] min_phrase_secs`, default 0): a 0.6 s pause only cuts a phrase that long or longer (sentences read with small pauses stay whole: digits, names), a 2 s pause always cuts. Adaptive threshold (`NoiseFloor`): floor = quietest frame of the last 3 s (unknown for the first 1 s unless seeded), threshold = floor + `noise_margin_db`, clamped to [-44, -20] dBFS; buffered frames are re-judged when it moves. `Dictation` seeds each capture with the floor the previous one learned |
| `src/dictation/mic_test.rs` | Settings' **Test microphone**: pure `MicTest` (segmenter → `MicView`: level, floor, threshold, speech, phrases) + `MicTestRun` (mic thread in the window process; stops when not polled for 5 s, or after 5 min) |
| `src/dictation/capture.rs` | `feed_source` (`[dictation] source`: Mic → `mic_device`, System → loopback of `system_device`); `encode_clip` (a phrase → its own small Opus clip); hands phrases to an optional channel that closes when the recording ends; mic → level meter + mono Opus clip `<output_dir>/dictation/YYYY/MM/YYYY-MM-DD_HHMMSS.opus` (`.part` while writing, no sidecar); fed by its own mic stream (`start`) or by the warm mic's tap (`start_warm`, seeded with the warm mic's noise floor) |
| `src/dictation/warm_mic.rs` | `[dictation] mic_ready` (`off` / `recent` = 5 min after a dictation / `always`): keeps the mic open between dictations, because a mic opened on the key press gives 0.5–1.2 s of silence first and the first words are lost. A pump thread feeds a pure `Fanout`: a 0.3 s rolling pre-roll (memory only) while idle, a dictation's `Tap` ring (pre-roll first, then live) while one runs; learns the noise floor all along. `Dictation::sync_warm` opens/closes it (never during a dictation; reopens when `mic_device` changes); `device_changed` (default mic changed, resume from sleep) restarts its stream |
| `src/dictation/client.rs` | hand-written loopback HTTP client for the transcriber (`health`, `status` (health + model), `load`, `dictate`, `shutdown`; no chunked replies); `AUDCAP_TRANSCRIBER_ADDR` overrides `127.0.0.1:8765` |
| `src/dictation/service.rs` | `SpeechService`: launcher + health poller (active model, loading, failed) + stop plan; backs the tray's **Speech service** submenu (pure `menu_view`: "Start with <model>" when off, ticked active model + switch via `POST /api/load` when on, Stop). `MODELS` mirrors the transcriber's `CATALOG`. A tray start passes the model as `AUDCAP_TRANSCRIBER_MODEL`; dictation and the window start with the model loaded last |
| `src/dictation/paste.rs` | plain-text clipboard → Ctrl+V, old text restored after ~500 ms; non-text clipboard → text typed with Unicode `SendInput`; elevated target → left on the clipboard + toast; `send_menu_mask_key` (VK 0xFF) |
| `src/dictation/overlay_scene.rs`, `overlay.rs` | **pure** rendering of a rounded-rectangle badge (144×96 px at 100%; listening = an eleven-bar waveform in the logo red that dances with the voice, plus a voice-reactive halo and ripples, starting / transcribing = a light running round the rim, error = red flash; no text) and the Win32 layered window showing it |
| `src/dictation/rawinput.rs` | Raw Input message-only window on its own thread → `Receiver<Stamped>`; `detect_next_key` for Settings |

## Output

`<output_dir>/YYYY/MM/YYYY-MM-DD_HHMM_<App>.opus` + `.json` sidecar
(`status: complete | recovered`, trigger, apps, devices, channel map, pauses,
markers). Files are `.part` while recording. `.md` = the transcript, `.summary.md` = the summary;
`.summary.<prompt id>.md` = one per prompt (`.summary.md` = the former follow-up email);
`<output_dir>/summary-prompts/<id>.md` = the prompts (`# <name>`, then the text).

## Config

`%APPDATA%\AudCap\config.toml` (override with `AUDCAP_CONFIG`): capture_mode,
mic_device, system_device (render endpoint for loopback), output_dir, bitrate_kbps, auto_record, trigger_apps,
release_grace_secs (10), min_duration_secs (30), hotkeys, start_with_windows,
transcriber_dir (empty = auto), web_port (8766, 0 = off), `[[connections]]` (speech services: `id` (stable, never `local`), `name`, `kind` (`http` = OpenAI-compatible | `ws` = the office speech service WebSocket | `claude` | `llm` = OpenAI-compatible chat, summaries only; any other string = made by a newer build: kept with its unknown fields in `extra`, never used), `base_url`, `api_key`, `model` (http needs it; ws optional = left out of the URL), `language` (empty or `auto` = the server detects it), `config_dir` (claude: the Claude Code folder), `thinking` (llm: `on` | `off`, empty = the server decides)), `[transcription] service` (`local` (default) or an http connection id: what Transcribe uses), `[summary] service` (an llm connection id, empty (default) = none), `[dictation]`: enabled (true), hold_key and
toggle_key (`KeyId` names, default `RightAlt`; empty = off), keep_audio (true),
max_secs (300, clamped 5–600), paste_mode (`live` (default) | `end`; local service only), `service` (`local` (default) = the transcriber phrase by phrase, or a connection id: http = phrase by phrase when `api_phrases` (default true), else the whole clip on release; ws/claude = streamed live), `source` (`mic` (default) | `system`: what the speech service hears),
noise_margin_db (10, clamped 3–30: speech threshold above the learned noise floor).
Logs: `%APPDATA%\AudCap\logs` (`AUDCAP_LOG=debug` for more). Old files (no
`[[connections]]` and no `transcription.service`; an NPU-era `[transcription] device` doesn't
count) are migrated on read by `config_migrate.rs`: `[speech_api]` → `speech-api` (and the
Transcription service), the dictation `engine`/`server`/`server_url`/`api_key`/`model` →
the Dictation service (`speech-api`, `speech-api-dictation` (own model), `speech-api-ws`,
`dictation-server`; ws ones get a `ws://`/`wss://` address; a custom server with an empty URL counts as the shared one; no URL at all
= `local`), `[claude]` / `engine = "claude"` → `claude`. Those old fields are
`skip_serializing`: read by the migration only, gone after the next save.

## Frontend (`frontend/`)

One app for both pages; hash router in `App.svelte` (no top bar:
Recordings links to Settings at the bottom of its list, Settings back at the top of its menu). Tokens are CSS variables in `src/app.css` (light + dark via
`data-theme` on `<html>`, see `lib/theme.ts`) mapped into Tailwind with `@theme inline` (`bg-panel`,
`text-muted`, `text-me`, …); shared classes `.btn`, `.quiet-btn`, `.icon-btn`, `.input`,
`.hint`, `.range` live there too. CSP in `index.html` allows only self +
`http://127.0.0.1:8765`.

| File | Role |
| ------ | ------ |
| `src/lib/api.ts` | `local` (same origin) and `transcriber` clients, `Config` type, `ApiError` |
| `src/lib/transcriber.svelte.ts` | pure `reduce` (offline keeps last state; `finishedJobIds`) + `createTranscriber()`: one request at a time, next poll 2 s after the previous reply |
| `src/lib/service.ts` | pure Start/Stop state (`settle`, `phase`): starting until the API answers or the launched process exits (failure = exit code + log tail), stopping until it goes away (15 s timeout); wired into `createTranscriber` (`service`, `startService`, `stopService`) and `components/ServiceButton.svelte` |
| `src/lib/theme.ts` | System / Light / Dark (Settings → General; localStorage `audcap.theme`); sets `data-theme` on `<html>`, which `app.css` keys the dark tokens on; `main.ts` applies it before mount |
| `src/lib/speech.ts` | service model suggestions (`SPEECH_MODELS`, a `<datalist>`) and Language picker options (`speechLanguages`) |
| `src/lib/numbers.ts` | `clampInt` for Settings number fields (same ranges as `Config::sanitized`) |
| `src/lib/keys.ts` | dictation key choices for Settings: `COMMON_KEYS`, `keyLabel`, `keyOptions` (ids are `KeyId` names) |
| `src/lib/transcript.ts` | parses the transcript `.md` (same regexes as `markdown.py`; the only reader of the format). A line's speaker is any label (`Me`, `Others`, `Speaker` for a one-channel file sent to Whisper Max): `name` as written, `speaker` = side (`Me` → me, anything else → others) |
| `src/lib/{format,apps,recordings,listen,playback}.ts` | times, day groups and labels, trigger-app split/join; merge recordings + jobs, `sameFolder`, `playerAction` (Transcribe / Cancel / Redo), `note`, `transcribeProblem`; Listen gains, `toggleSpeaker` (one of the two is always heard); speeds, `jump`, slider keys |
| `src/routes/Recordings.svelte` | list, page (title, Transcript / Summary), player docked at the bottom. The one Transcribe / Cancel / Redo button is in the player; the rest is in the “⋯” `Menu`. Transcribe follows Settings → Transcription (`uses`/`problem` from the config; no switch here); why it can't be used is shown on a recording without a transcript, else as the button's tooltip; polls `/api/speech/jobs`; refreshes every 5 s, on focus and when a job finishes |
| `src/lib/trim.ts`, `components/TrimBar.svelte` | Recordings' **Trim…**: pure `TrimRange` (`setStart`/`setEnd` keep ≥ 1 s, `canSave`, `lengthLabel`), `TrimTarget` both/me/others (`trimSummary`, `confirmText`); the bar (Both/Me/Others for stereo) sets Start/End from the player's position, binds range + target up for the waveform shading, confirms, `POST /api/trim`, then bumps the player's `version` (`audioUrl(id, version)`) so it reloads the file |
| `src/lib/settingsTabs.ts` | Settings sections in the left menu (Recording / Auto-record / Dictation / Transcription / Services / Shortcuts / General, each with a page description) from the hash `#/settings/<section>`; `dirtyTabs` (dot on sections with unsaved edits; all `hotkeys` count as Shortcuts) |
| `src/lib/meter.ts` | mic-test meter: `levelDb`, `levelPct` |
| `src/components/MicTest.svelte` | Dictation tab: live level bar with noise-floor and threshold marks, polls `/api/mic-test` every 100 ms, restarts on mic/margin change, stops when hidden |
| `src/routes/Settings.svelte` | left menu + one page per section, Windows-Settings style (groups of rows: `Card` = heading + divided panel, `Field` = label/help left, control right); a Save/Discard bar docked under the page when dirty. Auto-record and Dictation have their on/off switch in the page header. Dictation (Keys with Detect…, Speech: **Service** + Test, `api_phrases` for http, paste mode for local; Audio; Fine-tuning; mic test); Transcription (**Service** for recordings; the transcriber: Start/Stop, Load model); Services (a `ServiceCard` per connection, **+ Add service** in the header); Shortcuts (every hotkey); General (start with Windows, theme, which is not part of Save) |
| `src/lib/connections.ts` | **pure** mirror of `connections.rs`: `KINDS`, `PRESETS` (Groq, OpenAI, Office WebSocket, Claude, other OpenAI-compatible), `newId`, `addService`, `duplicateService`, `choices` (This PC + services that can do the feature; a deleted choice stays visible), `usedBy`, `problem` |
| `src/lib/summary.ts`, `src/lib/prompts.ts`, `src/components/{SummaryView,PromptSettings,PromptEditor}.svelte` | **pure** `splitEmail` (summary / notes under "Check before sending") and `toHtml` (small Markdown → HTML, escapes first), `toPasteHtml` (the same for Outlook and Teams: no margins, empty paragraphs between blocks, inline table borders), `toText` (no Markdown marks); `pick`, `fieldsFor` (which details a prompt uses), draft checks (`PromptEditor` has a Preview / Edit toggle: rendered or raw Markdown), the last prompt (localStorage `audcap.prompt`). The Summary view: prompts on the left; details + Summarize, or the summary (Redo; Copy = HTML + text). Prompts are edited in Settings → Summaries. Runs are per recording and prompt, and like the open draft kept while the window is open |
| `src/components/ServiceCard.svelte` | one service: name, address, key, model, language (claude: the folder), Test via `/api/speech/test`, Duplicate, Delete (disabled while used) |
| `src/lib/waveform.ts`, `components/Waveform.svelte` | per-speaker waveforms, the player's seek bar (arrow keys too); a click on a speaker's name mutes them: pure `bars` (slice max, scaled to the channel's loudest, floor 0.12, ^0.6 curve), `timeAt`, `rowsFor`, `trimShade`; the component fetches `local.peaks(id, 1500, version)` (module cache by id+version), draws canvases, click/drag seeks, shades what a trim would cut |
| `src/components/Player.svelte` | `<audio>` → Web Audio splitter → per-channel gain → both ears; play, ±10 s, speed, volume, then its children (the Transcribe button or the trim bar); exports `seek()`/`play()`/`pause()` |
| `src/components/TranscriptView.svelte` | timestamp seek, playing line highlight + scroll; a muted speaker's lines are hidden (`visibleSegments`; never for a one-channel file) |

## Transcription (`backend/transcriber/`, Python, separate from the exe)

The Rust exe doesn't transcribe. `backend/transcriber/` is a uv project (Python
3.11, pinned deps, torch from the PyTorch CPU index) serving an API only (the
window is its UI): `uv run python -m app` → `http://127.0.0.1:8765/`. The window's
Start button runs that (see `src/transcriber.rs`); Stop calls `POST /api/shutdown`. Settings in
`backend/transcriber/settings.toml` (`AUDCAP_TRANSCRIBER_SETTINGS` overrides the path;
use it with a scratch `recordings_dir`/`cache_dir` for live runs). Recordings dir
defaults to `output_dir` from AudCap's config.toml; the window disables
Transcribe when the two folders differ.

| File | Role |
| ------ | ------ |
| `app/server.py` | `build()` wires store + engines and starts loading the startup model; routes: `/api/state`, `POST /api/load`, `POST /api/transcribe`, `POST /api/cancel`, `GET /api/health` (`{ok, model, loading, failed}` for the tray), `POST /api/dictate` (Opus clip in the body → `{text}`; 409 no model chosen, 503 loading, 500 load failed, 400 bad/empty audio, 413 too large), `POST /api/shutdown` (`__main__` sets uvicorn `should_exit`, closes the engine, `os._exit`); Host-header check (DNS rebinding); CORS for `http://audcap.localhost` only |
| `app/jobs.py` | one worker thread, queue, cancel; decode → chunk → engine → `<name>.md` |
| `app/engines.py` | `BarkEngine` (Underdog Bark 3.0 via transformers `ParakeetForTDT`, batches of 4; `device` `auto`/`cpu`/`gpu`/`cuda`: `gpu` = encoder on Intel graphics via OpenVINO with inputs padded to full batches and 256-frame multiples so few shapes get compiled, `auto` falls back to CPU with a log warning) and `WhistleEngine` (`cactus-needle`, telemetry off; one model per process and ~2 cores each, so `workers` > 1 = a `ProcessPoolExecutor` of Whistles, `close()` terminates them); pinned HF revisions; `CATALOG`; `EngineCache` holds one model: `load_async` + `status()` for the header, jobs `get()` the active one |
| `app/store.py` | SQLite `transcriber.db` in the cache folder: `models` (list shown in Settings, order from `CATALOG`; `enabled` hides one) and `prefs.model` (loaded last, reloaded at startup unless `AUDCAP_TRANSCRIBER_MODEL` names another) |
| `app/bark_loader.py` | vendored `.bark` unpacker (CC-BY-4.0, see `BARK_NOTICE`); never exec downloaded code. `cached_state_dict` keeps the unpacked weights as `unpacked-<rev8>.safetensors` (fp16) next to `model.bark`; `load_openvino` exports the encoder once to `encoder-<rev8>.xml/.bin` and compiles it (blobs in `<cache>/ov_cache`), then replaces `model.encoder.forward`; OpenVINO telemetry module blocked; cache files written as temp + rename |
| `app/dictation.py` | one dictation clip → text with the active engine; cuts in between a running job's pieces (engines take `turn=`) |
| `app/audio.py` | PyAV decode of the Ogg Opus (family 1 multistream works) → 16 kHz per speaker |
| `app/chunking.py` | pure: energy VAD, pieces ≤ 20 s cut at pauses / quietest frame |
| `app/markdown.py`, `app/recordings.py` | transcript format (writer; `frontend/src/lib/transcript.ts` reads it); listing/sidecars/path checks |

- Measured (155U): Bark 3-4x real time on speech on the CPU (silence is skipped),
  10-13x with the encoder on the integrated GPU (2-3 words in 400 differ); the
  encoder is 85% of the CPU time. First load 2-3 min (unpack 46 s, convert 45 s,
  compile 55 s), later loads ~40 s, of which ~35 s is importing torch/transformers.
  Tried without gain: thread counts, batch 8, OpenVINO on CPU (3.8x), dynamic int8
  (no faster, 72/401 words changed). NPU not tried. Whistle is faster than CPU Bark
  but less accurate (1 process 2.1-2.7x, 4 processes 6.6-7.1x; 6 were slower than 4); Whistle `language = "auto"` mislabels short noisy
  pieces, so the default is `en`.
- Old OpenVINO cache folders directly in `%LOCALAPPDATA%\AudCap` (`venv`, `models`,
  `ov_cache`, `tmp`) are unused; the current ones are under `AudCap\transcriber\`.

## Build internals

- Static C runtime: `.cargo/config.toml` adds `+crt-static`. The exe needs no VC++ Redistributable.
- libopus uses the static runtime through `CMAKE_POLICY_VERSION_MINIMUM=3.15` and `CMAKE_TOOLCHAIN_FILE=.cargo/static-crt.cmake`. Without them, the link gives LNK4217 warnings.
- `Cargo.toml` builds `audiopus_sys` at opt-level 2 in dev. At opt-level 0, CMake builds "Debug" (`/MDd`), and the link fails on `__imp__CrtDbgReportW`.
- Without CMake, set `LIBOPUS_LIB_DIR=<dir>` (with `<dir>\lib\opus.lib`) to link a prebuilt libopus.
- `build.rs` makes the exe icon, embeds version info and a DPI-aware manifest, and stages `frontend/dist` for `include_dir!`. When `dist` is missing, it uses a placeholder page, so `cargo test --lib` needs no npm.
- `build.ps1` builds with 10 of every 14 logical processors (10 on a 14-core machine; `-Jobs N` changes this). All cores make the machine stall.
- `copy-release.bat` installs the release exe in `C:\Drive\Software\Apps\audio-capture`. It stops the transcriber and AudCap, copies the exe, links `transcriber\` to the repo, and starts the tray.

## Known issues

- libopus compiles without optimization: the `cmake` crate removes `/O*` flags. Recording uses about 16% of one core. Possible fix (not tested): `CL=/O2` in `.cargo/config.toml` `[env]`.
- Windows Media Player plays only the mic channel of the stereo files. WebView2 plays both channels.
- `audio::capture::tests::stream_stays_continuous_across_a_restart` (ignored) fails on the Intel SST mic. Suspected cause (not verified): `Clock::push` re-anchors before `fill_gap` pads the stall.
- AudCap does not handle shutdown or sign-out during a recording (no `WM_ENDSESSION`). The next start marks the file "recovered".
- Dictation: the first clip after a long idle can lose about 0.5 s. Keyboards that hide Fn from Windows cannot bind it.
- Small open items: mixer slow-side drift; config writes are not atomic; capture failures fill the log; apps are not carried across a split; `live_consent_store_is_readable` reads the real registry.
