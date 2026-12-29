//! A recording's waveform: the loudest sample of each channel in `buckets`
//! equal slices of the recording, for the Recordings page's per-speaker
//! waveforms. Decodes at 8 kHz (enough to see speech) on every core: the file
//! is cut into runs of packets, each decoded on its own thread after 80 ms of
//! lead-in so the decoder has settled.

use std::io::{Read, Seek};

use anyhow::{bail, Context, Result};
use audiopus_sys as ffi;

use super::extract::{parse_head, Head};

const RATE: i32 = 8_000;
/// Samples at 48 kHz per decoded sample.
const STEP: i64 = (48_000 / RATE) as i64;
/// Longest Opus packet: 120 ms.
const MAX_FRAME: usize = (RATE as usize) * 120 / 1000;
/// Lead-in decoded before each run, at 48 kHz (RFC 7845 §4.2: 80 ms).
const PREROLL: i64 = 3840;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Peaks {
    /// Length of the recording (final granule minus pre-skip).
    pub secs: f64,
    /// Per channel (file order: 0 = mic, 1 = system), `buckets` values in 0..=1.
    pub channels: Vec<Vec<f32>>,
}

pub fn peaks(r: impl Read + Seek, buckets: usize) -> Result<Peaks> {
    if buckets == 0 {
        bail!("no buckets");
    }
    let mut packets = ogg::PacketReader::new(r);
    let head = parse_head(&packets.read_packet().context("read OpusHead")?.context("empty file")?.data)?;
    packets.read_packet().context("read OpusTags")?.context("no OpusTags")?;
    // Every packet with its output time (48 kHz, pre-skip removed).
    let mut list: Vec<(i64, Vec<u8>)> = Vec::new();
    let mut pos = -(head.pre_skip as i64);
    let mut last_granule = 0u64;
    while let Some(p) = packets.read_packet().context("read packet")? {
        if p.last_in_page() {
            last_granule = last_granule.max(p.absgp_page());
        }
        let n = unsafe { ffi::opus_packet_get_nb_samples(p.data.as_ptr(), p.data.len() as i32, 48_000) };
        if n <= 0 {
            continue; // damaged: skipped, like a lost packet
        }
        list.push((pos, p.data));
        pos += n as i64;
    }
    let total = last_granule.saturating_sub(head.pre_skip) as i64;
    let mut out = vec![vec![0f32; buckets]; head.channels];
    if total > 0 && !list.is_empty() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
        let per = list.len().div_ceil(threads).max(50);
        let parts: Vec<Result<Vec<Vec<f32>>>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..list.len())
                .step_by(per)
                .map(|from| {
                    let (list, head) = (&list, &head);
                    s.spawn(move || run(head, list, from, (from + per).min(list.len()), total, buckets))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("decoder thread panicked")))).collect()
        });
        for part in parts {
            for (o, p) in out.iter_mut().zip(part?) {
                o.iter_mut().zip(p).for_each(|(a, b)| *a = a.max(b));
            }
        }
    }
    // Three decimals are plenty for drawing and keep the JSON small.
    out.iter_mut().flatten().for_each(|v| *v = (*v * 1000.0).round() / 1000.0);
    Ok(Peaks { secs: total as f64 / 48_000.0, channels: out })
}

/// Peaks of packets `from..to`, decoding from the lead-in before `from`.
fn run(head: &Head, list: &[(i64, Vec<u8>)], from: usize, to: usize, total: i64, buckets: usize) -> Result<Vec<Vec<f32>>> {
    let mut out = vec![vec![0f32; buckets]; head.channels];
    let begin = list[from].0;
    let lead = list[..from].partition_point(|(t, _)| *t < begin - PREROLL);
    let mut err = 0;
    let dec = unsafe { ffi::opus_multistream_decoder_create(RATE, head.channels as i32, head.streams, head.coupled, head.mapping.as_ptr(), &mut err) };
    if dec.is_null() || err != 0 {
        bail!("opus decoder: error {err}");
    }
    let _guard = DecGuard(dec);
    let mut pcm = vec![0f32; MAX_FRAME * head.channels];
    // Bucket `b` covers output time [edge(b), edge(b + 1)).
    let edge = |b: usize| (b as u128 * total as u128).div_ceil(buckets as u128) as i64;
    let (mut b, mut next) = (0usize, edge(1));
    for (i, (t0, data)) in list.iter().enumerate().take(to).skip(lead) {
        let got = unsafe { ffi::opus_multistream_decode_float(dec, data.as_ptr(), data.len() as i32, pcm.as_mut_ptr(), MAX_FRAME as i32, 0) };
        if got <= 0 || i < from {
            continue; // lead-in: decoded only to settle the decoder
        }
        for (k, frame) in pcm[..got as usize * head.channels].chunks_exact(head.channels).enumerate() {
            let t = t0 + k as i64 * STEP;
            if t < 0 {
                continue;
            }
            if t >= total {
                return Ok(out);
            }
            while t >= next {
                b += 1;
                next = edge(b + 1);
            }
            for (ch, v) in out.iter_mut().zip(frame) {
                ch[b] = ch[b].max(v.abs().min(1.0));
            }
        }
    }
    Ok(out)
}

struct DecGuard(*mut ffi::OpusMSDecoder);

impl Drop for DecGuard {
    fn drop(&mut self) {
        unsafe { ffi::opus_multistream_decoder_destroy(self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::FRAME;
    use crate::encode::opus_ogg::OggOpusWriter;
    use std::io::Cursor;

    /// `secs` of stereo: in each 3 s, the system has a tone in second 1, the mic in second 2.
    fn file(secs: usize) -> Vec<u8> {
        let mut w = OggOpusWriter::new(Vec::new(), 2, 32_000, &[]).unwrap();
        for f in 0..secs * 50 {
            let mut pcm = vec![0f32; FRAME * 2];
            let ch = match f % 150 {
                50..100 => 0,
                0..50 => 1,
                _ => 2,
            };
            if ch < 2 {
                for i in 0..FRAME {
                    let t = (f * FRAME + i) as f32 / 48_000.0;
                    pcm[i * 2 + ch] = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
                }
            }
            w.write_frame(&pcm).unwrap();
        }
        w.finish().unwrap()
    }

    /// Buckets at a second boundary are skipped: the codec smears onsets a little.
    fn check(p: &Peaks, per_sec: usize) {
        let (me, others) = (&p.channels[0], &p.channels[1]);
        for (b, (&m, &o)) in me.iter().zip(others).enumerate() {
            let at = b % per_sec;
            if at == 0 || at + 1 == per_sec {
                continue;
            }
            let sec = (b / per_sec) % 3;
            let (want_me, want_o) = (sec == 1, sec == 0);
            assert!(if want_me { m > 0.3 } else { m < 0.05 }, "me at bucket {b}: {m}");
            assert!(if want_o { o > 0.3 } else { o < 0.05 }, "others at bucket {b}: {o}");
        }
    }

    #[test]
    fn peaks_show_who_speaks_when() {
        let p = peaks(Cursor::new(file(3)), 30).unwrap();
        assert!((p.secs - 3.0).abs() < 0.001, "{}", p.secs);
        assert_eq!(p.channels.len(), 2);
        assert!(p.channels.iter().all(|c| c.len() == 30));
        check(&p, 10);
    }

    #[test]
    fn peaks_of_a_long_file_split_across_threads_agree() {
        // 60 s = 3000 packets: many runs, each with its own decoder.
        let p = peaks(Cursor::new(file(60)), 240).unwrap();
        assert!((p.secs - 60.0).abs() < 0.001, "{}", p.secs);
        check(&p, 4);
    }

    #[test]
    fn peaks_of_a_mono_file_have_one_channel() {
        let mut w = OggOpusWriter::new(Vec::new(), 1, 32_000, &[]).unwrap();
        for _ in 0..50 {
            w.write_frame(&vec![0.25f32; FRAME]).unwrap();
        }
        let p = peaks(Cursor::new(w.finish().unwrap()), 5).unwrap();
        assert_eq!(p.channels.len(), 1);
        assert!((p.secs - 1.0).abs() < 0.001);
    }

    #[test]
    fn peaks_reject_zero_buckets_and_junk() {
        assert!(peaks(Cursor::new(file(1)), 0).is_err());
        assert!(peaks(Cursor::new(b"not ogg".to_vec()), 10).is_err());
    }

    /// Timing on a real recording: `$env:AUDCAP_PEAKS_FILE=...; cargo test --lib peaks_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn peaks_speed() {
        let path = std::env::var("AUDCAP_PEAKS_FILE").expect("AUDCAP_PEAKS_FILE");
        let t = std::time::Instant::now();
        let p = peaks(std::io::BufReader::new(std::fs::File::open(path).unwrap()), 2000).unwrap();
        println!("{:.0} s of audio in {:?}", p.secs, t.elapsed());
    }
}
