# Trim a recording: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Trim the start and end of a recording from the Recordings tab, losslessly, with the sidecar and transcript kept in step.

**Architecture:** A new pure module `trim.rs` copies Ogg Opus packets within the range (pre-skip and final granule give sample-exact cuts) and rewrites the sidecar `Meta` and the transcript Markdown. `POST /api/trim` writes temp files, then renames them over the originals. The frontend gets a pure `lib/trim.ts` and a `TrimBar.svelte` under the player.

**Tech Stack:** Rust (`ogg`, `audiopus_sys`, `serde_json`), Svelte 5 + TypeScript, vitest.

**Spec:** `docs/superpowers/specs/2026-12-16-trim-recording-design.md`

## Global constraints

- Leave everything uncommitted (CLAUDE.md rule 1). This replaces the skill's commit steps.
- Test first. `npm run check` must give 0 errors and 0 warnings.
- Run builds from PowerShell.
- At least 1 s of audio is kept. `0 <= start < end`. `end` is clamped to the file length.

## Review focus

1. `start = 0` and `end = length`: the cut is a no-op, and the file stays playable and the same length. Pinned in Task 1.
2. A cut at a packet that is not on a page boundary: the length must still be sample-exact. Pinned in Task 1 (cuts at 0.37 s / 1.61 s).
3. The trim is saved while the player holds the old file: the player must reload. Handled with a `version` query param (Task 3).
4. A sidecar that is missing or unparsable: still trim the audio, and leave the sidecar alone. Pinned in Task 2.
5. Transcript lines exactly at `start`/`end`: `start` is kept, `end` is dropped. Pinned in Task 1.

---

### Task 1: `trim.rs`, the pure core

**Files:** create `backend/recorder/src/trim.rs`, register it in `lib.rs`.

**Produces:**
- `pub fn trim_ogg(r: impl Read + Seek, w: impl Write, start_secs: f64, end_secs: f64) -> Result<f64>`: the new length in seconds.
- `pub fn trim_meta(m: &Meta, start_secs: f64, end_secs: f64) -> Meta`
- `pub fn trim_transcript(md: &str, start_secs: f64, end_secs: f64) -> String`
- `pub fn trim_files(opus: &Path, start_secs: f64, end_secs: f64) -> Result<f64>`: temp files plus renames, `.opus` first.

**Tests** (build the input with `OggOpusWriter` into a `Vec`: 1 s silence, 1 s of a 440 Hz tone, 1 s silence):
- `trim_keeps_the_range_exactly`: trim 1.0..2.0. `extract(..).total_secs` is within 1 ms of 1.0, and the RMS over the trimmed piece is above 0.1.
- `trim_odd_cuts_are_sample_exact`: trim 0.37..1.61, length 1.24 ± 1 ms.
- `trim_whole_range_is_noop_length`: trim 0..99. Length is within 1 ms of the original.
- `trim_rejects_bad_ranges`: `end <= start`, and less than 1 s kept, give an error.
- `trim_meta_shifts_and_drops`: markers at 0.5/1.5/2.5 with a 1..2 range keep one at 0.5. Pauses likewise. `duration_secs` is 1.0. `start` moves later by 1 s, `end` moves earlier by 1 s.
- `trim_transcript_retimes_lines`: lines at 00:00:05, 00:00:10 and 00:00:20 with a 10..20 range give one line `[00:00:00]`. `- **Duration:** 0:10` is rewritten. Other lines are untouched.

**Algorithm for `trim_ogg`:** read OpusHead (pre-skip `P`) and OpusTags. For each packet, `n = opus_packet_get_nb_samples` and `pos` = the running sample count. Keep a packet if `pos+n-P > S-3840` and `pos-P < E`, where `S`/`E` are in 48 kHz samples. `f` = `pos` of the first kept packet. New pre-skip `P' = S+P-f`. Granule = `pos+n-f`, except the last packet, which gets `E+P-f`. Pages end every 50 packets, and the last page has EndStream. The tags are copied verbatim, and the head has bytes 10..12 patched. Return `(E-S)/48000`.

### Task 2: `POST /api/trim`

**Files:** modify `backend/recorder/src/web_api/mod.rs`.

- Route `"trim" => only(Method::POST, …)`, body `{id, start, end}`. It answers `{duration_secs}`. It gives 404 for an unknown id, 400 for bad JSON or a bad range, and 500 for an I/O failure.
- Tests: `trim_route_cuts_audio_sidecar_and_transcript` (a real Opus file built in the test), `trim_route_without_sidecar_still_trims`, `trim_route_rejects_bad_range`, `trim_route_unknown_id_is_404`, `trim_route_is_post_only`.
- Not added to `server.rs` `ROUTES`, so the tray doesn't expose it.

### Task 3: Frontend

**Files:** create `frontend/src/lib/trim.ts` and `trim.test.ts`, and `components/TrimBar.svelte`. Modify `lib/api.ts` (`trim(id, start, end)`, and `audioUrl(id, version?)`), `components/Player.svelte` (an optional `version` prop), and `routes/Recordings.svelte`.

- `lib/trim.ts`: `type TrimRange = {start: number; end: number}`, `setStart(r, t, total)`, `setEnd(r, t, total)` (clamped to `[0,total]`; a start past the end pushes the end out, and vice versa), `keptSecs(r)`, `canSave(r, total)` (kept ≥ 1, and not the whole file), `lengthLabel(r, total)` → `"1:02:14 → 48:30"`.
- Tests cover each function, including the clamp and push cases.
- `TrimBar`: Start and End rows, each with a time and a **Set to current position** button, the length label, **Save trim** (confirm: "Trim this recording to …? The cut audio is deleted for good."), and **Cancel**.
- In Recordings, a **Trim…** pill next to "Show in folder", disabled while `rec.job` is queued or running. After a save, refresh the list, bump the player's `version`, and close the bar.

### Task 4: Verify and document

- Run `.\build.ps1 -Test` and `npm run check`, then `.\build.ps1 -Dev`.
- Update `docs/architecture.md` (the `trim.rs` row and the `/api/trim` route) and `README.md` (a Recordings line).
