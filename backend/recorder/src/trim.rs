//! Trimming a finished recording to `[start, end)`: the Ogg Opus file (lossless:
//! packets are copied, the new pre-skip and final granule cut sample-exact,
//! RFC 7845 §4.2 and §4.4), its sidecar and its transcript.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use audiopus_sys as ffi;
use ogg::PacketWriteEndInfo;

use crate::audio::extract::parse_head;
use crate::session::Meta;

/// The shortest recording a trim may leave.
pub const MIN_KEPT_SECS: f64 = 1.0;

/// Copies the packets of `[start_secs, end_secs)` from `r` to `w`; `end_secs`
/// past the end means the end. Returns the new length in seconds.
pub fn trim_ogg<R: Read + Seek>(mut r: R, w: impl Write, start_secs: f64, end_secs: f64) -> Result<f64> {
    const RATE: f64 = 48_000.0;
    /// Decoding restarts this far before the cut so the decoder has settled (RFC 7845 §4.2: 80 ms).
    const PREROLL: i64 = 3840;
    if !(start_secs.is_finite() && end_secs.is_finite()) || start_secs < 0.0 || end_secs <= start_secs {
        bail!("invalid range {start_secs}..{end_secs}");
    }
    // First pass: the length, from the final granule.
    let (pre_skip, last_granule) = {
        let mut packets = ogg::PacketReader::new(&mut r);
        let head = parse_head(&packets.read_packet().context("read OpusHead")?.context("empty file")?.data)?;
        let mut last = 0u64;
        while let Some(p) = packets.read_packet().context("read packet")? {
            if p.last_in_page() {
                last = last.max(p.absgp_page());
            }
        }
        (head.pre_skip, last)
    };
    let total = last_granule.saturating_sub(pre_skip) as i64;
    let s = (start_secs * RATE).round() as i64;
    let e = ((end_secs * RATE).round() as i64).min(total);
    if ((e - s) as f64) < MIN_KEPT_SECS * RATE {
        bail!("a trim must keep at least {MIN_KEPT_SECS} s (the recording is {:.1} s)", total as f64 / RATE);
    }

    r.seek(std::io::SeekFrom::Start(0))?;
    let mut packets = ogg::PacketReader::new(r);
    let head_packet = packets.read_packet()?.context("empty file")?;
    let serial = head_packet.stream_serial();
    let p = pre_skip as i64;
    let tags = packets.read_packet()?.context("no OpusTags")?;
    let mut out = ogg::PacketWriter::new(w);

    let mut pos: i64 = 0; // decoded samples so far, pre-skip included
    let mut first: Option<i64> = None; // `pos` of the first kept packet
    let mut held: Option<(Vec<u8>, i64)> = None; // newest kept packet and its granule
    let mut in_page = 0u32;
    while let Some(packet) = packets.read_packet()? {
        let data = packet.data;
        let n = unsafe { ffi::opus_packet_get_nb_samples(data.as_ptr(), data.len() as i32, RATE as i32) };
        if n <= 0 {
            continue; // damaged: dropped, as a decoder would treat it as lost
        }
        let n = n as i64;
        let (t0, t1) = (pos - p, pos + n - p);
        pos += n;
        if t1 <= s - PREROLL {
            continue;
        }
        if t0 >= e {
            break;
        }
        let f = match first {
            Some(f) => f,
            None => {
                let f = pos - n;
                let new_skip = u16::try_from(s + p - f).context("pre-skip out of range")?;
                let mut h = head_packet.data.clone();
                h[10..12].copy_from_slice(&new_skip.to_le_bytes());
                out.write_packet(h, serial, PacketWriteEndInfo::EndPage, 0)?;
                out.write_packet(tags.data.clone(), serial, PacketWriteEndInfo::EndPage, 0)?;
                *first.insert(f)
            }
        };
        if let Some((prev, granule)) = held.replace((data, pos - f)) {
            in_page += 1;
            let info = if in_page >= PACKETS_PER_PAGE {
                in_page = 0;
                PacketWriteEndInfo::EndPage
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            out.write_packet(prev, serial, info, granule as u64)?;
        }
    }
    let (Some(f), Some((last, _))) = (first, held) else { bail!("nothing to keep in {start_secs}..{end_secs}") };
    // The final granule cuts the last packet at `e` (end trimming, RFC 7845 §4.4).
    out.write_packet(last, serial, PacketWriteEndInfo::EndStream, (e + p - f) as u64)?;
    out.into_inner().flush()?;
    Ok((e - s) as f64 / RATE)
}

/// Packets per Ogg page, as the recorder writes them (one page a second).
const PACKETS_PER_PAGE: u32 = 50;

fn secs_duration(secs: f64) -> chrono::Duration {
    chrono::Duration::milliseconds((secs * 1000.0).round() as i64)
}

/// The sidecar after a trim to `[start_secs, end_secs)` (audio time). Markers
/// and pauses outside are dropped, the rest shifted; the wall-clock start and
/// end move by the audio cut plus the pauses inside the cut parts.
pub fn trim_meta(m: &Meta, start_secs: f64, end_secs: f64) -> Meta {
    let paused = |keep: &dyn Fn(f64) -> bool| -> f64 {
        m.pauses
            .iter()
            .filter(|p| keep(p.at_secs))
            .filter_map(|p| p.end.map(|e| (e - p.start).num_milliseconds() as f64 / 1000.0))
            .sum()
    };
    let mut out = m.clone();
    out.duration_secs = end_secs - start_secs;
    out.start = m.start + secs_duration(start_secs + paused(&|at| at <= start_secs));
    out.end = m.end.map(|e| e - secs_duration((m.duration_secs - end_secs).max(0.0) + paused(&|at| at >= end_secs)));
    out.markers.retain(|x| x.at_secs >= start_secs && x.at_secs < end_secs);
    out.markers.iter_mut().for_each(|x| x.at_secs -= start_secs);
    out.pauses.retain(|x| x.at_secs > start_secs && x.at_secs < end_secs);
    out.pauses.iter_mut().for_each(|x| x.at_secs -= start_secs);
    out
}

/// `**[HH:MM:SS] ` at the start of a transcript line: (seconds, the rest after `[..]`).
fn line_time(line: &str) -> Option<(u64, &str)> {
    let rest = line.strip_prefix("**[")?;
    let (stamp, after) = rest.split_once(']')?;
    let mut parts = stamp.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || m.len() != 2 || s.len() != 2 || !after.starts_with(' ') {
        return None;
    }
    Some((h.parse::<u64>().ok()? * 3600 + m.parse::<u64>().ok()? * 60 + s.parse::<u64>().ok()?, after))
}

/// Like the transcriber's `markdown.duration`: `m:ss`, or `h:mm:ss` from an hour up.
fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The transcript Markdown after a trim: lines starting in `[start, end)` are
/// kept and re-timed, the rest dropped (with the blank line after each);
/// `Duration` is rewritten. Anything else stays as written.
pub fn trim_transcript(md: &str, start_secs: f64, end_secs: f64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut skip_blank = false;
    for raw in md.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if skip_blank && line.is_empty() {
            skip_blank = false;
            continue;
        }
        skip_blank = false;
        if let Some((t, after)) = line_time(line) {
            let t = t as f64;
            if t < start_secs.floor() || t >= end_secs {
                skip_blank = true;
                continue;
            }
            let s = (t - start_secs).max(0.0) as u64;
            out.push(format!("**[{:02}:{:02}:{:02}]{after}", s / 3600, s / 60 % 60, s % 60));
        } else if line.starts_with("- **Duration:** ") {
            out.push(format!("- **Duration:** {}", fmt_duration(end_secs - start_secs)));
        } else {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

/// `x.opus` -> `x.opus.trim`: not listed (not `*.opus`) and not recovered (not `.part`).
fn temp_of(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".trim");
    PathBuf::from(s)
}

/// Trims `opus` and, when they exist, its `.json` sidecar and `.md` transcript.
/// Everything is written to temp files first; then the `.opus` is renamed over
/// the original first, so a file in use leaves all three as they were.
pub fn trim_files(opus: &Path, start_secs: f64, end_secs: f64) -> Result<f64> {
    rewrite(opus, |temps| {
        let tmp = temp_of(opus);
        temps.push((tmp.clone(), opus.to_path_buf()));
        let secs = trim_ogg(BufReader::new(File::open(opus)?), BufWriter::new(File::create(&tmp)?), start_secs, end_secs)?;
        let end = start_secs + secs;
        let json = opus.with_extension("json");
        if let Some(meta) = std::fs::read(&json).ok().and_then(|b| serde_json::from_slice::<Meta>(&b).ok()) {
            let tmp = temp_of(&json);
            std::fs::write(&tmp, serde_json::to_vec_pretty(&trim_meta(&meta, start_secs, end))?)?;
            temps.push((tmp, json));
        }
        let md = opus.with_extension("md");
        if let Ok(text) = std::fs::read_to_string(&md) {
            let tmp = temp_of(&md);
            std::fs::write(&tmp, trim_transcript(&text, start_secs, end))?;
            temps.push((tmp, md));
        }
        Ok(secs)
    })
}

/// Trims one speaker of a stereo recording (`ch` 0 = Me, 1 = Others): their
/// audio outside `[start, end)` is silenced and their transcript lines there
/// dropped. The length and the sidecar stay. Answers the length.
pub fn trim_speaker_files(opus: &Path, ch: usize, start_secs: f64, end_secs: f64) -> Result<f64> {
    rewrite(opus, |temps| {
        let tmp = temp_of(opus);
        temps.push((tmp.clone(), opus.to_path_buf()));
        let secs = silence_ogg(BufReader::new(File::open(opus)?), BufWriter::new(File::create(&tmp)?), ch, start_secs, end_secs)?;
        let md = opus.with_extension("md");
        if let Ok(text) = std::fs::read_to_string(&md) {
            let tmp = temp_of(&md);
            std::fs::write(&tmp, speaker_transcript(&text, SPEAKER_LABELS[ch], start_secs, end_secs))?;
            temps.push((tmp, md));
        }
        Ok(secs)
    })
}

/// Transcript labels of a stereo recording's channels.
const SPEAKER_LABELS: [&str; 2] = ["Me", "Others"];

/// Runs `write`, which fills `temps` with (temp, destination) pairs, the
/// `.opus` first; then renames the `.opus` (a failure there undoes everything)
/// and the rest (a failure there is only logged).
fn rewrite(opus: &Path, write: impl FnOnce(&mut Vec<(PathBuf, PathBuf)>) -> Result<f64>) -> Result<f64> {
    let mut temps: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = write(&mut temps).and_then(|secs| {
        std::fs::rename(&temps[0].0, opus).context("could not replace the recording (is it open somewhere?)")?;
        Ok(secs)
    });
    match result {
        Ok(secs) => {
            for (tmp, dst) in &temps[1..] {
                if let Err(e) = std::fs::rename(tmp, dst) {
                    tracing::warn!("trim: could not replace {}: {e}", dst.display());
                    let _ = std::fs::remove_file(tmp);
                }
            }
            Ok(secs)
        }
        Err(e) => {
            for (tmp, _) in &temps {
                let _ = std::fs::remove_file(tmp);
            }
            Err(e)
        }
    }
}

/// The transcript after `speaker`'s audio outside `[start, end)` was silenced:
/// their lines starting there are dropped (with the blank line after each).
pub fn speaker_transcript(md: &str, speaker: &str, start_secs: f64, end_secs: f64) -> String {
    let tag = format!(" {speaker}:**");
    let mut out: Vec<&str> = Vec::new();
    let mut skip_blank = false;
    for raw in md.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if skip_blank && line.is_empty() {
            skip_blank = false;
            continue;
        }
        skip_blank = false;
        if let Some((t, after)) = line_time(line) {
            let t = t as f64;
            if after.starts_with(&tag) && (t < start_secs.floor() || t >= end_secs) {
                skip_blank = true;
                continue;
            }
        }
        out.push(line);
    }
    out.join("\n")
}

/// Copies the recording in `r` to `w` with channel `ch`'s audio outside
/// `[start_secs, end_secs)` replaced by silence; the other channel's packets
/// and the page layout stay byte for byte. Packets the range touches are kept
/// whole (20 ms). Only for stereo files (two uncoupled streams). Answers the length.
pub fn silence_ogg<R: Read + Seek>(r: R, w: impl Write, ch: usize, start_secs: f64, end_secs: f64) -> Result<f64> {
    use crate::audio::opus_packet::{split, to_self_delimited};
    const RATE: f64 = 48_000.0;
    if !(start_secs.is_finite() && end_secs.is_finite()) || start_secs < 0.0 || end_secs <= start_secs {
        bail!("invalid range {start_secs}..{end_secs}");
    }
    let mut packets = ogg::PacketReader::new(r);
    let head_packet = packets.read_packet()?.context("empty file")?;
    let head = parse_head(&head_packet.data)?;
    if head.channels != 2 || head.streams != 2 || head.coupled != 0 {
        bail!("only a recording with both Me and Others can be trimmed for one speaker");
    }
    if ch >= 2 {
        bail!("channel {ch} out of range");
    }
    let stream = head.mapping[ch] as usize;
    let serial = head_packet.stream_serial();
    let tags = packets.read_packet()?.context("no OpusTags")?;
    let mut out = ogg::PacketWriter::new(w);
    out.write_packet(head_packet.data, serial, PacketWriteEndInfo::EndPage, 0)?;
    out.write_packet(tags.data, serial, PacketWriteEndInfo::EndPage, 0)?;
    let (s, e) = ((start_secs * RATE).round() as i64, (end_secs * RATE).round() as i64);
    let mut silence = Silence::default();
    let mut pos = -(head.pre_skip as i64);
    let mut last_granule = 0u64;
    while let Some(packet) = packets.read_packet()? {
        let info = if packet.last_in_stream() {
            PacketWriteEndInfo::EndStream
        } else if packet.last_in_page() {
            PacketWriteEndInfo::EndPage
        } else {
            PacketWriteEndInfo::NormalPacket
        };
        let granule = packet.absgp_page();
        if packet.last_in_page() {
            last_granule = last_granule.max(granule);
        }
        let mut data = packet.data;
        let n = unsafe { ffi::opus_packet_get_nb_samples(data.as_ptr(), data.len() as i32, RATE as i32) } as i64;
        if n > 0 {
            let (t0, t1) = (pos, pos + n);
            pos += n;
            if t1 <= s || t0 >= e {
                if let Some(parts) = split(&data, 2) {
                    let quiet = silence.packet(n as i32)?;
                    let quiet = if stream == 0 { to_self_delimited(&quiet).context("silence packet framing")? } else { quiet };
                    let mut rebuilt = Vec::with_capacity(data.len());
                    for (i, part) in parts.iter().enumerate() {
                        rebuilt.extend_from_slice(if i == stream { &quiet } else { part });
                    }
                    data = rebuilt;
                }
            }
        }
        out.write_packet(data, serial, info, granule)?;
    }
    out.into_inner().flush()?;
    Ok(last_granule.saturating_sub(head.pre_skip) as f64 / RATE)
}

/// Encoded silence for one mono stream, by frame size (48 kHz samples).
#[derive(Default)]
struct Silence(std::collections::HashMap<i32, Vec<u8>>);

impl Silence {
    fn packet(&mut self, n: i32) -> Result<Vec<u8>> {
        if let Some(p) = self.0.get(&n) {
            return Ok(p.clone());
        }
        let mut err = 0;
        let enc = unsafe { ffi::opus_encoder_create(48_000, 1, ffi::OPUS_APPLICATION_VOIP, &mut err) };
        if enc.is_null() || err != 0 {
            bail!("opus encoder: error {err}");
        }
        let zeros = vec![0f32; n as usize];
        let mut buf = vec![0u8; 1500];
        let mut len = 0;
        // A few frames in, the encoder sends its steady silence.
        for _ in 0..5 {
            len = unsafe { ffi::opus_encode_float(enc, zeros.as_ptr(), n, buf.as_mut_ptr(), buf.len() as i32) };
            if len < 0 {
                break;
            }
        }
        unsafe { ffi::opus_encoder_destroy(enc) };
        if len <= 0 {
            bail!("could not encode {n} samples of silence: {len}");
        }
        buf.truncate(len as usize);
        self.0.insert(n, buf.clone());
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::extract::extract;
    use crate::audio::FRAME;
    use crate::encode::opus_ogg::OggOpusWriter;
    use crate::session::{Devices, Marker, Pause, Status, Trigger};
    use chrono::{DateTime, Local, TimeZone};
    use std::io::Cursor;

    /// 1 s silence, 1 s 440 Hz tone, 1 s silence; stereo.
    fn three_secs() -> Vec<u8> {
        let mut w = OggOpusWriter::new(Vec::new(), 2, 32_000, &[]).unwrap();
        for f in 0..150 {
            let mut pcm = vec![0f32; FRAME * 2];
            if (50..100).contains(&f) {
                for i in 0..FRAME {
                    let t = (f * FRAME + i) as f32 / 48_000.0;
                    let v = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                    pcm[i * 2] = v;
                    pcm[i * 2 + 1] = v;
                }
            }
            w.write_frame(&pcm).unwrap();
        }
        w.finish().unwrap()
    }

    fn trimmed(start: f64, end: f64) -> (Vec<u8>, f64) {
        let mut out = Vec::new();
        let secs = trim_ogg(Cursor::new(three_secs()), &mut out, start, end).unwrap();
        (out, secs)
    }

    /// Length from the final granule minus pre-skip, as players see it.
    /// (`extract`'s `total_secs` counts whole packets, ignoring the end trim.)
    fn length(bytes: &[u8]) -> f64 {
        let mut r = ogg::PacketReader::new(Cursor::new(bytes));
        let head = crate::audio::extract::parse_head(&r.read_packet().unwrap().unwrap().data).unwrap();
        let mut last = 0;
        while let Some(p) = r.read_packet().unwrap() {
            last = p.absgp_page();
            if p.last_in_stream() {
                break;
            }
        }
        (last - head.pre_skip) as f64 / 48_000.0
    }

    fn rms(x: &[i16]) -> f64 {
        (x.iter().map(|&v| (v as f64 / 32768.0).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
    }

    #[test]
    fn trim_keeps_the_range_exactly() {
        let (out, secs) = trimmed(1.0, 2.0);
        assert!((secs - 1.0).abs() < 0.001, "{secs}");
        let p = extract(Cursor::new(&out), 0, 0.0, 10.0).unwrap();
        assert!((length(&out) - 1.0).abs() < 0.001, "{}", length(&out));
        assert!(rms(&p.samples[1600..14400]) > 0.1, "the tone is kept");
        let p = extract(Cursor::new(&out), 1, 0.0, 10.0).unwrap();
        assert!(rms(&p.samples[1600..14400]) > 0.1, "both channels");
    }

    #[test]
    fn trim_odd_cuts_are_sample_exact() {
        let (out, secs) = trimmed(0.37, 1.61);
        assert!((secs - 1.24).abs() < 0.001, "{secs}");
        let p = extract(Cursor::new(&out), 0, 0.0, 10.0).unwrap();
        assert!((length(&out) - 1.24).abs() < 0.001, "{}", length(&out));
        // Tone starts at 1.0 s in the original = 0.63 s in the trimmed file.
        let at = |s: f64| (s * 16_000.0) as usize;
        assert!(rms(&p.samples[at(0.05)..at(0.55)]) < 0.01, "silence before the tone");
        assert!(rms(&p.samples[at(0.7)..at(1.2)]) > 0.1, "the tone after it");
    }

    #[test]
    fn trim_whole_range_keeps_the_length() {
        let (out, secs) = trimmed(0.0, 99.0);
        assert!((secs - 3.0).abs() < 0.001, "{secs}");
        assert!((length(&out) - 3.0).abs() < 0.001, "{}", length(&out));
        assert!((length(&three_secs()) - 3.0).abs() < 0.001, "the helper agrees on the original");
    }

    #[test]
    fn trim_near_the_start_absorbs_the_lead_in() {
        // The cut is inside the first 80 ms: decoding starts at the first packet.
        let (out, secs) = trimmed(0.02, 1.5);
        assert!((secs - 1.48).abs() < 0.001, "{secs}");
        assert!((length(&out) - 1.48).abs() < 0.001, "{}", length(&out));
        let p = extract(Cursor::new(&out), 0, 0.0, 10.0).unwrap();
        let at = |s: f64| (s * 16_000.0) as usize;
        assert!(rms(&p.samples[at(1.03)..at(1.43)]) > 0.1, "the tone at 1.0 s now starts at 0.98 s");
    }

    #[test]
    fn trim_end_past_the_file_keeps_to_the_end() {
        let (out, secs) = trimmed(1.0, 99.0);
        assert!((secs - 2.0).abs() < 0.001, "{secs}");
        assert!((length(&out) - 2.0).abs() < 0.001, "{}", length(&out));
    }

    #[test]
    fn trimming_twice_adds_up() {
        let (once, _) = trimmed(0.5, 2.5);
        let mut twice = Vec::new();
        let secs = trim_ogg(Cursor::new(&once), &mut twice, 0.25, 1.75).unwrap();
        assert!((secs - 1.5).abs() < 0.001, "{secs}");
        assert!((length(&twice) - 1.5).abs() < 0.001, "{}", length(&twice));
    }

    #[test]
    fn trim_rejects_bad_ranges() {
        for (s, e) in [(2.0, 1.0), (1.0, 1.5), (-1.0, 0.5), (2.5, 9.0), (f64::NAN, 2.0)] {
            assert!(trim_ogg(Cursor::new(three_secs()), Vec::new(), s, e).is_err(), "{s}..{e}");
        }
    }

    #[test]
    fn trim_rejects_a_file_that_is_not_opus() {
        assert!(trim_ogg(Cursor::new(b"OggS nope".to_vec()), Vec::new(), 0.0, 2.0).is_err());
    }

    fn at(s: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 16, 10, 0, 0).unwrap() + chrono::Duration::seconds(s as i64)
    }

    fn meta() -> Meta {
        Meta {
            id: "x".into(),
            file: "x.opus".into(),
            start: at(0),
            end: Some(at(13)),
            duration_secs: 3.0,
            trigger: Trigger::Manual,
            apps: vec!["Teams".into()],
            devices: Devices::default(),
            channels: Default::default(),
            // 10 s pause at 2.5 s of audio: wall clock 13 s for 3 s of audio.
            pauses: vec![Pause { at_secs: 2.5, start: at(2), end: Some(at(12)) }],
            markers: vec![
                Marker { at_secs: 0.5, time: at(0) },
                Marker { at_secs: 1.5, time: at(1) },
                Marker { at_secs: 2.0, time: at(2) },
            ],
            status: Status::Complete,
        }
    }

    #[test]
    fn trim_meta_shifts_and_drops() {
        let m = trim_meta(&meta(), 1.0, 2.0);
        assert!((m.duration_secs - 1.0).abs() < 1e-9);
        assert_eq!(m.markers.len(), 1, "markers at 0.5 and 2.0 fall outside [1, 2)");
        assert!((m.markers[0].at_secs - 0.5).abs() < 1e-9);
        assert!(m.pauses.is_empty());
        assert_eq!(m.start, at(1));
        // Cut from the end: 1 s of audio plus the 10 s pause inside it.
        assert_eq!(m.end, Some(at(2)));
        assert_eq!(m.apps, vec!["Teams".to_string()]);
    }

    #[test]
    fn trim_meta_keeps_a_pause_inside_the_range() {
        let m = trim_meta(&meta(), 2.0, 3.0);
        assert_eq!(m.pauses.len(), 1);
        assert!((m.pauses[0].at_secs - 0.5).abs() < 1e-9);
        assert_eq!(m.start, at(2));
        assert_eq!(m.end, Some(at(13)));
    }

    #[test]
    fn trim_meta_after_a_pause_moves_the_start_past_it() {
        let m = trim_meta(&meta(), 2.6, 3.0);
        assert!(m.pauses.is_empty(), "the pause at 2.5 s is in the cut part");
        assert_eq!(m.start, at(0) + chrono::Duration::milliseconds(12_600), "2.6 s of audio plus the 10 s pause");
        assert_eq!(m.end, Some(at(13)));
        assert!(m.markers.is_empty());
    }

    #[test]
    fn trim_meta_without_an_end_keeps_none() {
        let mut m = meta();
        m.end = None;
        assert_eq!(trim_meta(&m, 0.0, 2.0).end, None);
    }

    const MD: &str ="# Transcript: Teams\n\n- **Recording:** `x.opus`\n- **Duration:** 0:30\n- **Transcribed with:** m on cpu\n\n**[00:00:05] Me:** before\n\n**[00:00:10] Others:** kept\n\n**[00:00:20] Me:** after\n";

    #[test]
    fn trim_transcript_retimes_lines() {
        let out = trim_transcript(MD, 10.0, 20.0);
        assert!(out.contains("**[00:00:00] Others:** kept"), "{out}");
        assert!(!out.contains("before") && !out.contains("after"), "{out}");
        assert!(out.contains("- **Duration:** 0:10\n"), "{out}");
        assert!(out.contains("- **Transcribed with:** m on cpu\n"), "other fields stay");
        assert!(out.starts_with("# Transcript: Teams\n"));
        assert!(!out.contains("\n\n\n"), "no blank-line runs where lines were dropped: {out:?}");
    }

    #[test]
    fn trim_transcript_keeps_hand_edits_and_labels() {
        let md = "# T\n\nA note.\n\n**[01:00:07] Speaker:** long\n";
        let out = trim_transcript(md, 3600.0, 7200.0);
        assert!(out.contains("A note."));
        assert!(out.contains("**[00:00:07] Speaker:** long"), "{out}");
    }

    #[test]
    fn trim_transcript_keeps_the_line_running_at_the_cut() {
        // Stamps are whole seconds: the 10 s line may run past 10.4 s, so it stays.
        let out = trim_transcript(MD, 10.4, 20.0);
        assert!(out.contains("**[00:00:00] Others:** kept"), "{out}");
        assert!(!out.contains("before"), "{out}");
    }

    #[test]
    fn trim_transcript_handles_crlf_and_long_durations() {
        let md = "- **Duration:** 2:00:00\r\n\r\n**[00:00:05] Me:** a\r\n\r\n**[01:30:00] Me:** b\r\n";
        let out = trim_transcript(md, 0.0, 3600.0);
        assert!(out.contains("- **Duration:** 1:00:00"), "{out:?}");
        assert!(out.contains("**[00:00:05] Me:** a"), "{out:?}");
        assert!(!out.contains(" b"), "{out:?}");
        assert!(!out.contains('\r'), "{out:?}");
    }

    #[test]
    fn trim_transcript_leaves_lines_that_only_look_like_stamps() {
        let md = "**[1:2:3] Me:** odd\n**[00:00:05]Me:** no space\n**[aa:bb:cc] Me:** text\n";
        assert_eq!(trim_transcript(md, 10.0, 20.0), md);
    }

    #[test]
    fn trim_files_rewrites_all_three() {
        let dir = tempfile::tempdir().unwrap();
        let opus = dir.path().join("x.opus");
        std::fs::write(&opus, three_secs()).unwrap();
        std::fs::write(opus.with_extension("json"), serde_json::to_vec(&meta()).unwrap()).unwrap();
        std::fs::write(opus.with_extension("md"), MD).unwrap();
        let secs = trim_files(&opus, 1.0, 2.0).unwrap();
        assert!((secs - 1.0).abs() < 0.001);
        assert!((length(&std::fs::read(&opus).unwrap()) - 1.0).abs() < 0.001);
        let m: Meta = serde_json::from_slice(&std::fs::read(opus.with_extension("json")).unwrap()).unwrap();
        assert!((m.duration_secs - 1.0).abs() < 0.001);
        assert!(std::fs::read_to_string(opus.with_extension("md")).unwrap().contains("- **Duration:** 0:01"));
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 3, "no temp files left: {left:?}");
    }

    #[test]
    fn trim_files_without_sidecar_or_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let opus = dir.path().join("x.opus");
        std::fs::write(&opus, three_secs()).unwrap();
        std::fs::write(opus.with_extension("json"), "{not json").unwrap();
        trim_files(&opus, 0.0, 2.0).unwrap();
        assert_eq!(std::fs::read_to_string(opus.with_extension("json")).unwrap(), "{not json", "unparsable sidecar left alone");
        assert!(!opus.with_extension("md").exists());
    }

    #[test]
    fn trim_files_bad_range_leaves_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let opus = dir.path().join("x.opus");
        let bytes = three_secs();
        std::fs::write(&opus, &bytes).unwrap();
        assert!(trim_files(&opus, 2.0, 1.0).is_err());
        assert_eq!(std::fs::read(&opus).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn trim_files_recording_in_use_changes_nothing() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let opus = dir.path().join("x.opus");
        let bytes = three_secs();
        std::fs::write(&opus, &bytes).unwrap();
        let json = serde_json::to_vec(&meta()).unwrap();
        std::fs::write(opus.with_extension("json"), &json).unwrap();
        std::fs::write(opus.with_extension("md"), MD).unwrap();
        // A player holding the file: others may read it but not replace it.
        const FILE_SHARE_READ: u32 = 1;
        let held = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&opus).unwrap();
        let err = trim_files(&opus, 1.0, 2.0).unwrap_err();
        drop(held);
        assert!(err.to_string().contains("open somewhere"), "{err:#}");
        assert_eq!(std::fs::read(&opus).unwrap(), bytes);
        assert_eq!(std::fs::read(opus.with_extension("json")).unwrap(), json);
        assert_eq!(std::fs::read_to_string(opus.with_extension("md")).unwrap(), MD);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3, "no temp files left");
    }

    /// `rms` of channel `ch` of `bytes` between `a` and `b` seconds.
    fn level(bytes: &[u8], ch: usize, a: f64, b: f64) -> f64 {
        let p = extract(Cursor::new(bytes), ch, 0.0, 10.0).unwrap();
        rms(&p.samples[(a * 16_000.0) as usize..(b * 16_000.0) as usize])
    }

    fn silenced(ch: usize, start: f64, end: f64) -> (Vec<u8>, f64) {
        let mut out = Vec::new();
        let secs = silence_ogg(Cursor::new(three_secs()), &mut out, ch, start, end).unwrap();
        (out, secs)
    }

    #[test]
    fn silence_me_after_the_range_keeps_others_and_the_length() {
        let (out, secs) = silenced(0, 0.0, 1.5);
        assert!((secs - 3.0).abs() < 0.001, "{secs}");
        assert!((length(&out) - 3.0).abs() < 0.001, "{}", length(&out));
        assert!(level(&out, 0, 1.05, 1.45) > 0.1, "my audio in the range stays");
        assert!(level(&out, 0, 1.6, 1.95) < 0.01, "my audio after it is gone");
        assert!(level(&out, 1, 1.6, 1.95) > 0.1, "others untouched");
        assert!(level(&out, 1, 1.05, 1.45) > 0.1, "others untouched");
    }

    #[test]
    fn silence_others_before_the_range() {
        let (out, _) = silenced(1, 1.5, 3.0);
        assert!(level(&out, 1, 1.05, 1.45) < 0.01, "others before the range gone");
        assert!(level(&out, 1, 1.6, 1.95) > 0.1, "others in the range stay");
        assert!(level(&out, 0, 1.05, 1.45) > 0.1, "me untouched");
    }

    #[test]
    fn silence_rejects_mono_files_bad_channels_and_ranges() {
        let mut w = OggOpusWriter::new(Vec::new(), 1, 32_000, &[]).unwrap();
        for _ in 0..100 {
            w.write_frame(&[0.0; FRAME]).unwrap();
        }
        let mono = w.finish().unwrap();
        assert!(silence_ogg(Cursor::new(mono), Vec::new(), 0, 0.0, 1.0).is_err());
        assert!(silence_ogg(Cursor::new(three_secs()), Vec::new(), 2, 0.0, 1.0).is_err());
        assert!(silence_ogg(Cursor::new(three_secs()), Vec::new(), 0, 2.0, 1.0).is_err());
    }

    #[test]
    fn speaker_transcript_drops_only_that_speakers_lines_outside() {
        let out = speaker_transcript(MD, "Me", 0.0, 15.0);
        assert!(out.contains("**[00:00:05] Me:** before"), "{out}");
        assert!(out.contains("**[00:00:10] Others:** kept"), "{out}");
        assert!(!out.contains("after"), "{out}");
        assert!(out.contains("- **Duration:** 0:30"), "length unchanged: {out}");
        assert!(!out.contains("\n\n\n"), "{out:?}");
        let out = speaker_transcript(MD, "Others", 12.0, 30.0);
        assert!(!out.contains("kept") && out.contains("before") && out.contains("after"), "{out}");
    }

    #[test]
    fn trim_files_for_one_speaker_leaves_sidecar_and_length() {
        let dir = tempfile::tempdir().unwrap();
        let opus = dir.path().join("x.opus");
        std::fs::write(&opus, three_secs()).unwrap();
        let json = serde_json::to_vec(&meta()).unwrap();
        std::fs::write(opus.with_extension("json"), &json).unwrap();
        std::fs::write(opus.with_extension("md"), MD).unwrap();
        let secs = trim_speaker_files(&opus, 0, 0.0, 1.5).unwrap();
        assert!((secs - 3.0).abs() < 0.001);
        let bytes = std::fs::read(&opus).unwrap();
        assert!(level(&bytes, 0, 1.6, 1.95) < 0.01);
        assert_eq!(std::fs::read(opus.with_extension("json")).unwrap(), json);
        let md = std::fs::read_to_string(opus.with_extension("md")).unwrap();
        assert!(!md.contains("before") && !md.contains("after") && md.contains("kept"), "{md}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3, "no temp files left");
    }

    /// On a real recording: `$env:AUDCAP_PEAKS_FILE=...; cargo test --lib silence_real_file -- --ignored`.
    #[test]
    #[ignore]
    fn silence_real_file() {
        use crate::audio::peaks::peaks;
        let bytes = std::fs::read(std::env::var("AUDCAP_PEAKS_FILE").expect("AUDCAP_PEAKS_FILE")).unwrap();
        let mut out = Vec::new();
        silence_ogg(Cursor::new(&bytes), &mut out, 0, 0.0, 60.0).unwrap();
        let (a, b) = (peaks(Cursor::new(&bytes), 100).unwrap(), peaks(Cursor::new(&out), 100).unwrap());
        assert_eq!(a.secs, b.secs);
        assert_eq!(a.channels[1], b.channels[1], "others unchanged");
        let from = (60.0 / a.secs * 100.0).ceil() as usize + 1;
        assert!(b.channels[0][from..].iter().all(|&v| v < 0.01), "{:?}", &b.channels[0][from..]);
        assert!(a.channels[0][from..].iter().any(|&v| v > 0.05), "the original had audio there");
    }
}
