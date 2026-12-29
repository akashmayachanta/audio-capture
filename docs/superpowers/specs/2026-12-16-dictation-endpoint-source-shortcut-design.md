# Dictation: own endpoint, WebSocket engine, system-audio input, shortcut

Approved 2026-12-16.

## Why

Testing dictation means talking into the mic again and again. The user wants to
play audio (a video, a recording) and let dictation transcribe it, against the
office speech service (`~/speechservice` on gpu23, port 3050), which streams over
a WebSocket. Dictation should also get a start/stop shortcut like recording has.

## Goals

1. `[hotkeys] dictation` (default `ctrl+alt+D`): a global hotkey that starts a
   hands-free dictation and stops it on the next press. Same as a double-tap.
   Empty = off. Hold-to-talk and double-tap stay.
2. `[dictation] source`: `mic` (default) or `system` (loopback of
   `system_device`, the same endpoint recordings use). The warm mic is not used
   with `system`.
3. `[dictation] engine = "ws"`: streams 16 kHz PCM to the speech service's
   `WS /v1/audio/transcriptions/ws?model=&language=` and turns each
   `{"type":"utterance","text":…}` into a phrase.
4. `[dictation] server`: `same` (default: `[speech_api] base_url` and api key) or
   `custom` (`server_url` and its own `api_key`). Applies to both the `api` (HTTP)
   and `ws` engines. A non-empty key goes on the WebSocket handshake as
   `Authorization: Bearer <key>` and `X-API-Key: <key>`.
   The WebSocket URL is derived: `http(s)://host:port/v1` →
   `ws(s)://host:port/v1/audio/transcriptions/ws`.
5. `[dictation] model`: model for the `api`/`ws` engines; empty = `[speech_api] model`.
   Language comes from `[speech_api] language`.
6. Settings: Dictation tab gets Audio input, the WebSocket engine choice, the
   server choice + URL, model, and a Test button (connect, wait for `ready`).
   The Recording tab's shortcut list gets Dictation.

## Non-goals

- No change to recording, meeting transcription, or the Claude/local engines'
  behaviour (they also get the system-audio input).
- No translation endpoint.

## Approaches

- **A. Reuse the Claude streaming worker with a protocol trait (picked).** The
  worker already buffers until confirm, decimates to 16 kHz, streams, closes and
  waits for the tail. A small protocol trait (open message, keepalive, close
  message, parser) lets the speech service share it. Least new code, same tested
  timing.
- B. A separate worker for the speech service: duplicates ~150 lines of tested
  logic.
- C. Send phrases cut locally over HTTP (`api` engine with a custom URL only):
  no streaming, but the user asked for the WebSocket.

## Protocol (speech service)

Client → `{"type":"init","chunk_ms":200}` (optional); server → `{"type":"ready",…}`;
client → binary PCM s16le 16 kHz mono; server → `{"type":"utterance","text":…}`
per utterance, `{"type":"error","detail":…}`; client → `{"type":"session_end"}`.
Server closes after 30 s without audio (no keepalive message exists; audio keeps
it alive). Close codes 4004 unknown model, 4005 model failed to load, 4003 task
unsupported.

## Left to the builder

Toast wording; where the Test endpoint lives (`/api/dictation/test`); Settings layout.
