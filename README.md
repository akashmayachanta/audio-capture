# AudCap

A Windows tray app that records meetings: **your microphone on the left
channel, system audio (everyone else) on the right**, so transcripts can label
"Me" and "Others" without speaker detection. It also does dictation and
transcribes recordings, on this machine or through a speech API.

- **Auto-record** when an allow-listed app (Teams, Zoom, Webex, Slack, Chrome,
  Edge, Firefox, or any exe you add) starts using the microphone.
- **Manual** start/stop, pause, split and markers from the tray or hotkeys.
- **Dictation**: hold Right Alt, speak, release; the text is typed where your
  cursor is.
- **Transcription**: on this PC (built in, offline) or through any
  OpenAI-compatible speech API.

## Using it

Run `audcap.exe`. The tray icon is grey (idle), blue (armed, waiting for a
meeting), red (recording) or amber (paused).

| Hotkey     | Action         |
|------------|----------------|
| Ctrl+Alt+R | start / stop   |
| Ctrl+Alt+P | pause / resume |
| Ctrl+Alt+S | split now      |
| Ctrl+Alt+M | add marker     |

**Recordings…** and **Settings…** in the tray menu open the AudCap window.

- **Recordings**: recordings by day; the lines icon marks the ones with a transcript.
  Select one to read its transcript (click a timestamp to play from there).
  The player is at the bottom: one waveform per speaker (Me, Others) shows who talks
  when. Click or drag on it to play from there. Click **Me** or **Others** to mute that
  speaker and hide their lines. Next to it: 10 seconds back or forward, speed, volume,
  and **Transcribe** (**Cancel** while it runs, **Redo** once there is a transcript).
  **⋯** has Show in folder, Trim, Delete transcript and Delete recording.
  **Trim…** cuts off the start or the end of a recording that ran too long: play
  to a spot, then **Set** the Start or the End there, and **Save trim**. The cut
  audio is deleted for good. The sidecar and the transcript are cut to match.
  Pick **Me** or **Others** in the trim bar to trim one speaker only: their audio
  outside Start–End is muted and their transcript lines there are removed. The
  recording keeps its length, and the other speaker stays as it was.
  **Summary**, next to Transcript, writes minutes and more (see [Summaries](#summaries)).
- **Settings**, with a menu on the left: **Recording** (capture devices, folder,
  quality), **Auto-record** (meeting apps, timing), **Dictation** (keys, service,
  audio input, fine-tuning, microphone test), **Transcription** (the service
  recordings use, the LLM for summaries, the language for This PC), **Services** (the speech
  servers and LLMs), **Shortcuts** (all global hotkeys) and **General** (start with Windows,
  theme). **Save** writes `config.toml`; the tray picks it up right away.
- The window opens maximised.

## Services

Set each speech server up once on **Settings → Services**, then pick one per
feature: **Dictation → Service** and **Transcription → Service**. **This PC**
means the speech recognition built into AudCap: offline, nothing to install. **+ Add service** has presets:

| Preset | Type | Fills in |
|---|---|---|
| Groq | HTTP | `https://api.groq.com/openai/v1`, `whisper-large-v3-turbo` |
| OpenAI | HTTP | `https://api.openai.com/v1`, `whisper-1` |
| Office speech service | WebSocket | (address: e.g. `ws://10.10.64.23:3050/v1`) |
| Claude | Claude | your Claude Code sign-in (dictation only) |
| Other OpenAI-compatible server | HTTP | `faster-whisper-large-v3` |
| LLM for summaries | LLM | (address and chat model; summaries only, never speech to text) |

An HTTP or LLM service needs an address and a model. A WebSocket service needs only an
address (`ws://` or `wss://`; an old `http://` one still works): an empty API key sends none, an empty model lets the server pick its
default. **Test** on each card checks it. A service can't be deleted while
Dictation, Transcription or Summaries uses it. Only HTTP services can transcribe
recordings. Old config files (`[speech_api]`, the dictation server fields,
`[claude]`) are turned into services the first time AudCap reads them.

## Dictation

| Gesture | What happens |
|---|---|
| Hold **Right Alt**, speak, release | the text is pasted where the cursor is |
| Double-tap **Right Alt** | hands-free until you double-tap again |
| **Ctrl+Alt+D** | starts or stops hands-free dictation (change it in Settings → Dictation) |
| **Esc** | cancels |

A small pill at the bottom of the screen shows the state: your voice as a moving red waveform
while it listens, a calm wave while the model loads (amber) or the last text is on its way
(indigo). With **This PC**, a card above it shows what it hears as you speak. The words correct
themselves until the sentence is finished; only then are they typed into your app, so this
works over any app, a terminal included.

With **Service: This PC** the speech recognition built into AudCap does it,
offline. The first dictation after a break takes about a second longer (the model loads). The tray's **Dictation service**
and **Transcription service** menus switch between This PC and the services on
**Settings → Services**; the one in use is ticked. Keys and paste mode are in **Settings → Dictation**. For an HTTP service, phrases end at
pauses: speech has to be **Speech margin** dB (default 10) above the room's
noise, which AudCap measures as you talk. **Audio input** can be the microphone or **System audio** (what your speakers play), for dictating from a video or a call. **Test microphone** on the same page
shows the level, the noise floor and the threshold live. Clips are kept in
`<output_dir>\dictation\` unless you turn off **Keep the audio**.

Dictation can use any service instead (see [Services](#services)). With an
HTTP service, **Send each phrase while I talk** sends phrases as you go (off: the
whole dictation in one request when you stop). With a WebSocket or Claude
service, the text streams back while you talk; in hands-free mode it is pasted
as it comes (hold-to-talk pastes on release). **Test** checks the service.

## Transcription

Nothing is transcribed by itself: click **Transcribe** on a recording. The mic
and system channels are transcribed separately, so every line is **Me** or
**Others**. **Settings → Transcription → Service** decides which of the two
below does it.

**This PC**: [TinyASR](https://github.com/dkaraush/tinyasr) on the CPU, offline, built into
`audcap.exe` with its English/Russian/Ukrainian model. It recognizes the language set in
**Settings → Transcription → Language**. **Auto** detects English, Hindi or Telugu, once per dictation and once per side of a recording. It writes what was said; it does not translate. Hindi, Telugu and other languages
in that list are a one-time download (30 to 39 MB, from Hugging Face). **Custom words** there are names
and terms it should listen for, such as `PostgreSQL`: add the ones it gets wrong (at most 64). They help,
but do not always win. A dictation goes ahead of a
recording that is being transcribed. For a language not in the list, put its model file (such as
`pl-cs-sk.tzf.gz`, from the `models` folder of the TinyASR repo) into `%APPDATA%\AudCap\models` and set
`language = "pl"` under `[transcription]` in `config.toml`.

**An HTTP service**: any OpenAI-compatible `/audio/transcriptions` endpoint
(OpenAI, Groq, a local Whisper server), set up on Settings → Services and picked
as the Transcription service. A Whisper Max server gets the whole recording as
one meeting job. For any other server the tray sends each
speaker's audio in pieces of up to 10 minutes, skipping silence. Models that
don't return timestamps (e.g. `gpt-4o-transcribe`) get 30-second pieces
instead. Jobs run in the tray, one at a time, and keep going after the window
closes.

Either way the transcript is `<name>.md` next to the recording:

```markdown
# Transcript: 2026-10-19_1430_Teams
- **Recording:** `2026-10-19_1430_Teams.opus`
…
**[00:01:23] Me:** Hello everyone.

**[00:01:25] Others:** Hi, can you hear me?
```

## Summaries

Turns a transcript into meeting minutes (full or short), client requirements or
interview notes, or whatever your own prompt asks for.

1. **Settings → Services → + Add service → LLM for summaries**: fill in the address
   (up to `/v1`), key and model of any OpenAI-compatible chat API, then **Test** and
   save. The first LLM you add is picked for summaries; change it in **Settings →
   Summaries**. **Thinking** turns a model's reasoning on or off (e.g. Qwen on
   Ollama); **Server default** sends nothing about it. **Stream** shows a summary
   while it is being written.
2. On a transcribed recording open **Summary**, pick a prompt, type the attendees
   (optional; the transcript only knows Me and Others) and click **Summarize**. Keep the window open
   until it is done.
3. **Copy**, then paste into Outlook or a Teams message: bold text, lists and
   the table are kept. Notes under “Check before sending”
   are left out.

The transcript, the prompt and the names you type are sent to that service.

Prompts are edited in **Settings → Summaries**, or as files: **Open folder** shows
`<output_dir>\summary-prompts`, one `.md` per prompt (`# Name`, then what the
summary should contain). `base.md` there holds the rules added to every prompt (who
Me and Others are, use only what was said, what to check). In Settings a prompt opens as a preview; **Edit** shows
the raw Markdown. AudCap writes the default ones there once; a changed or
deleted one stays so. Delete the `.seeded` file there to get deleted defaults
back. **Redo** on a summary makes it again. Each prompt keeps its own summary of
a recording.

## Output

```
<output_dir>/2026/10/2026-10-19_1430_Teams.opus   Ogg Opus, 48 kHz (L = mic, R = system)
<output_dir>/2026/10/2026-10-19_1430_Teams.json   sidecar: times, apps, devices, channels, pauses, markers, status
<output_dir>/2026/10/2026-10-19_1430_Teams.md     transcript, once made
<output_dir>/2026/10/2026-10-19_1430_Teams.summary.minutes.md   summary, one per prompt
<output_dir>/summary-prompts/                     the summary prompts
```

- Files are `*.part` while recording. After a crash they are finished on the
  next start with `"status": "recovered"`.
- Auto recordings shorter than `min_duration_secs` (30 s) are discarded.
- Stereo files use two separate Opus streams. Windows Media Player plays only
  the mic; use the AudCap window, VLC or ffmpeg.

## Config

`%APPDATA%\AudCap\config.toml` (or the path in `AUDCAP_CONFIG`). Every field is
optional; Settings edits all of them.

```toml
capture_mode = "both"          # both | mic | system
mic_device = ""                # empty = Windows default
system_device = ""             # speakers/headset to record "others" from; empty = Windows default
output_dir = "C:\\Users\\me\\Documents\\AudCap"
bitrate_kbps = 24              # per channel
auto_record = true
trigger_apps = ["Teams", "Zoom", "Webex", "Slack", "Chrome", "Edge", "Firefox"]
release_grace_secs = 10        # stop this long after the meeting app releases the mic
min_duration_secs = 30
start_with_windows = false
web_port = 8766                # local API for other apps; 0 = off; read when the tray starts

[hotkeys]
start_stop = "ctrl+alt+R"
pause = "ctrl+alt+P"
split = "ctrl+alt+S"
marker = "ctrl+alt+M"
dictation = "ctrl+alt+D"       # hands-free start / stop

[dictation]
enabled = true
hold_key = "RightAlt"          # "" = off
toggle_key = "RightAlt"        # double-tap; "" = off
keep_audio = true
max_secs = 300
paste_mode = "live"            # live = as you speak (hands-free); end = all at once
service = "local"              # "local" = this PC, or a [[connections]] id
api_phrases = true             # HTTP service: send each phrase while you talk
noise_margin_db = 10           # speech must be this many dB above the room noise (3-30)

[transcription]
service = "whisper-max"        # what Transcribe uses: "local" (this PC) or an HTTP [[connections]] id
language = "en"                # the language spoken, on this PC (dictation too); "auto" = en, hi or te
words = []                     # names and terms to listen for, on this PC (dictation too)

[summary]
service = ""                   # an LLM [[connections]] id; "" = none

[[connections]]                # one per service (Settings → Services)
id = "whisper-max"             # stable; a rename keeps it
name = "Whisper Max"
kind = "http"                  # http (OpenAI-compatible) | ws (WebSocket) | claude | llm (summaries only)
                               # ws addresses are ws:// or wss://
base_url = "http://10.10.64.84:82/v1"
api_key = ""
model = "faster-whisper-large-v3"   # optional for ws
language = "en"                # "" = auto-detect
config_dir = ""                # claude only: the Claude Code folder; "" = the default sign-in
thinking = ""                  # llm only: "on" | "off"; "" = the server decides
```

Logs: `%APPDATA%\AudCap\logs` (`AUDCAP_LOG=debug` for more).

## Local API

The tray serves the recordings to other apps on this machine (such as
daily-driver's Recordings page) at `http://127.0.0.1:<web_port>/api/`, loopback
only:

| Route | |
|---|---|
| `GET recordings` | the list |
| `GET/PUT/DELETE transcript?id=` | a recording's `.md` |
| `DELETE recording?id=` | the recording, sidecar, transcript and summaries |
| `GET audio?id=` | the `.opus` (Range for seeking) |
| `GET pcm?id=&ch=&start=&secs=` | one channel as 16 kHz WAV |
| `GET/PUT speech/settings`, `POST speech/test` | the HTTP service recordings use (the Transcription one, else the first HTTP service); PUT edits it in place and never changes which service a feature uses. `speech/test` tests any service (body = a `[[connections]]` entry; no `kind` = http) |
| `GET speech/jobs`, `POST speech/transcribe`, `POST speech/cancel` | transcription jobs, with the service picked in Settings → Transcription (this PC included); `speech/jobs` also gives `uses` (`local`/`api`), `name` and `problem` for Settings → Transcription's choice |

## Layout

```
frontend/               Svelte app (the window's UI) -> frontend/dist, embedded in the exe
backend/recorder/       Rust crate -> audcap.exe (tray, capture, window, local API, transcription)
backend/tinyasr/        speech recognition on this PC (copy of github.com/dkaraush/tinyasr + its English model)
build.ps1               builds the frontend, then the exe
copy-release.bat        installs the release exe in C:\Drive\Software\Apps\audio-capture and starts it
```

## Building

Needs Rust (MSVC toolchain), the MSVC C++ build tools, CMake (for libopus) and
Node.js. Without admin rights: `uv tool install cmake` and `uv tool install
ninja` with a portable MSVC on `PATH`; `build.ps1` handles the rest.

```powershell
.\build.ps1 -Test -Start     # tests, release build, start the tray
.\copy-release.bat           # install that exe and start it
cd backend\recorder; cargo test --lib   # Rust unit tests
cd frontend; npm test                   # UI unit tests
```

Quit AudCap from the tray before rebuilding: Windows locks the running exe.
`build.ps1` options: `-Test`, `-Start`, `-Force` (kill a running AudCap),
`-Jobs`.
