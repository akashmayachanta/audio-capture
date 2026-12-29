# Trim a recording

## Intent

A recording sometimes runs longer than the meeting, for example when the user forgets to stop it or auto-record holds on. The user wants to cut the extra audio off in the Recordings tab, so the file, the length shown and the transcript cover only the meeting.

## Goals

- In the Recordings detail pane, a **Trim…** button opens a trim bar under the player.
- The bar has a **Start** and an **End**. Each has a "Set to current position" button (the player's position) and shows its time. The bar shows the new length: `1:02:14 → 48:30`.
- **Save trim** asks for confirmation, then rewrites the recording in place. **Cancel** closes the bar.
- The cut audio is deleted for good. There is no undo. This was the user's call (2026-12-16).
- The sidecar `.json` gets the new `duration_secs`. Markers and pauses outside the kept range are dropped, the rest are shifted by `-start`, and `end` is moved back by the time cut from the end.
- An existing transcript `.md` is cut the same way: lines that start outside `[start, end)` are dropped, the rest are re-timed by `-start`, and the `Duration` field is updated. Other lines and fields stay as they are.
- Trim is disabled while that recording has a queued or running transcription job.

## Non-goals

- No waveform view and no cutting out the middle. Only the start and the end can be trimmed.
- No trimming over the tray's loopback server (port 8766). The window only.
- Dictation clips are not covered.

## Anti-goals

- Lower audio quality: no decode and re-encode.
- A half-written recording: the write goes to a temp file, then a rename. If any step fails, the original files are left as they were.

## Approaches

1. **Copy Opus packets (chosen).** Copy the Ogg packets from about 80 ms before `start` up to the packet holding `end`. Write a new OpusHead whose pre-skip absorbs the lead-in, recount the granule positions from 0, and set the final granule to `end`, so players stop exactly there (RFC 7845 end trim). This is lossless, takes about a second for an hour of audio, and needs no encoder settings.
2. **Decode and re-encode** with the existing `extract` decoder and `OggOpusWriter`. Simple, but it loses some quality, is slower, and needs the original bitrate, which the file does not record.
3. **Trim in the Python transcriber.** This adds a dependency on a service that is optional and often not running. Rejected.

## Design

- `audio/trim.rs` (pure over `Read`/`Write`): `trim_ogg(r, w, start_secs, end_secs) -> Result<f64>` (the new length). The OpusTags packet is copied verbatim.
- Pure text helpers for the sidecar (`Meta`) and the transcript Markdown, each with unit tests.
- `web_api`: `POST /api/trim` `{id, start, end}`. It validates `0 <= start < end` and requires at least 1 s kept. It writes `.opus.trim` (and the `.json`/`.md` temp files), then renames each over the original, `.opus` first. It returns the new duration. A bad range gives 400, an unknown id 404.
- Frontend: `lib/trim.ts` (pure: clamp handles, new-length label, `canSave`) and `components/TrimBar.svelte`, wired into `Recordings.svelte`. After a save, the list refreshes and the player reloads the file.

## Left to the builder

- The exact layout of the trim bar, within the existing tokens and `.btn` classes.
- Error text wording.
