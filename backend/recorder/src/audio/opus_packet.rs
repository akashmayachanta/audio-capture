//! Opus multistream packets taken apart and put back together without decoding
//! (RFC 6716 §3.2 and Appendix B; RFC 7845 §5.1.1). Our stereo files hold two
//! uncoupled mono streams, so each speaker's audio is its own sub-packet: the
//! first stream in self-delimiting framing, the last in plain framing.

/// A frame length (§3.2.1): one byte below 252, else two. Returns (length, bytes used).
fn read_len(p: &[u8], at: usize) -> Option<(usize, usize)> {
    let b0 = *p.get(at)? as usize;
    if b0 < 252 {
        return Some((b0, 1));
    }
    Some((b0 + 4 * *p.get(at + 1)? as usize, 2))
}

/// Size in bytes of the self-delimited Opus packet at the start of `p` (Appendix B).
pub fn self_delimited_len(p: &[u8]) -> Option<usize> {
    let toc = *p.first()?;
    let total = match toc & 3 {
        0 => {
            let (n, k) = read_len(p, 1)?;
            1 + k + n
        }
        1 => {
            let (n, k) = read_len(p, 1)?;
            1 + k + 2 * n
        }
        2 => {
            let (n1, k1) = read_len(p, 1)?;
            let (n2, k2) = read_len(p, 1 + k1)?;
            1 + k1 + k2 + n1 + n2
        }
        _ => {
            let fc = *p.get(1)?;
            let (m, vbr, padded) = ((fc & 0x3f) as usize, fc & 0x80 != 0, fc & 0x40 != 0);
            if m == 0 {
                return None;
            }
            let mut at = 2;
            let mut pad = 0;
            if padded {
                loop {
                    let b = *p.get(at)? as usize;
                    at += 1;
                    if b == 255 {
                        pad += 254;
                    } else {
                        pad += b;
                        break;
                    }
                }
            }
            let mut sum = 0;
            // VBR: all M lengths (the last is the self-delimiting one); CBR: one.
            for _ in 0..if vbr { m } else { 1 } {
                let (n, k) = read_len(p, at)?;
                at += k;
                sum += n;
            }
            at + if vbr { sum } else { m * sum } + pad
        }
    };
    (total <= p.len()).then_some(total)
}

/// The sub-packets of a multistream packet with `streams` streams, in stream order.
pub fn split(p: &[u8], streams: usize) -> Option<Vec<&[u8]>> {
    let mut out = Vec::with_capacity(streams);
    let mut rest = p;
    for _ in 1..streams {
        let n = self_delimited_len(rest)?;
        out.push(&rest[..n]);
        rest = &rest[n..];
    }
    if streams > 0 {
        out.push(rest);
    }
    Some(out)
}

/// A plain single-frame (code 0) packet in self-delimiting framing: the length goes after the TOC.
/// None for other packet codes.
pub fn to_self_delimited(p: &[u8]) -> Option<Vec<u8>> {
    let (&toc, frame) = p.split_first()?;
    if toc & 3 != 0 || frame.len() > 1275 {
        return None;
    }
    let n = frame.len();
    let mut out = vec![toc];
    if n < 252 {
        out.push(n as u8);
    } else {
        let lo = 252 + (n - 252) % 4;
        out.push(lo as u8);
        out.push(((n - lo) / 4) as u8);
    }
    out.extend_from_slice(frame);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiopus_sys as ffi;

    /// Encodes `frames` 20 ms stereo frames as two uncoupled streams; `level` picks the signal.
    fn packets(bitrate: i32, level: impl Fn(usize, usize) -> f32) -> Vec<Vec<u8>> {
        let mapping = [0u8, 1];
        let mut err = 0;
        let enc = unsafe { ffi::opus_multistream_encoder_create(48_000, 2, 2, 0, mapping.as_ptr(), ffi::OPUS_APPLICATION_VOIP, &mut err) };
        assert_eq!(err, 0);
        unsafe { ffi::opus_multistream_encoder_ctl(enc, ffi::OPUS_SET_BITRATE_REQUEST, bitrate) };
        let mut out = Vec::new();
        let mut seed = 1u32;
        for f in 0..40 {
            let mut pcm = vec![0f32; 960 * 2];
            for i in 0..960 {
                for c in 0..2 {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let noise = (seed >> 16) as f32 / 32768.0 - 1.0;
                    pcm[i * 2 + c] = level(f, c) * noise;
                }
            }
            let mut buf = vec![0u8; 8000];
            let n = unsafe { ffi::opus_multistream_encode_float(enc, pcm.as_ptr(), 960, buf.as_mut_ptr(), buf.len() as i32) };
            assert!(n > 0);
            buf.truncate(n as usize);
            out.push(buf);
        }
        unsafe { ffi::opus_multistream_encoder_destroy(enc) };
        out
    }

    #[test]
    fn split_finds_both_streams_of_real_packets() {
        // Loud noise at a high bitrate gives frames over 252 bytes (two-byte lengths).
        for (bitrate, loud) in [(24_000, 0.3f32), (256_000, 0.9), (12_000, 0.0)] {
            for p in packets(bitrate, |f, c| if (f + c) % 3 == 0 { loud } else { 0.0 }) {
                let parts = split(&p, 2).unwrap();
                assert_eq!(parts.len(), 2);
                assert_eq!(parts[0].len() + parts[1].len(), p.len());
                for part in [parts[1]] {
                    let n = unsafe { ffi::opus_packet_get_nb_samples(part.as_ptr(), part.len() as i32, 48_000) };
                    assert_eq!(n, 960, "the second stream is a valid packet");
                }
            }
        }
    }

    #[test]
    fn self_delimited_round_trip() {
        for p in packets(256_000, |_, _| 0.9).into_iter().chain(packets(16_000, |_, _| 0.0)) {
            let parts = split(&p, 2).unwrap();
            let plain = parts[1];
            if plain[0] & 3 != 0 {
                continue;
            }
            let sd = to_self_delimited(plain).unwrap();
            assert_eq!(self_delimited_len(&sd), Some(sd.len()));
            // Rebuilt with stream 1's audio as stream 0, the packet still parses.
            let mut both = sd.clone();
            both.extend_from_slice(plain);
            assert_eq!(split(&both, 2).unwrap(), vec![&sd[..], plain]);
        }
    }

    #[test]
    fn self_delimited_codes_by_hand() {
        // Code 1: two frames of 3 bytes.
        assert_eq!(self_delimited_len(&[0b01, 3, 1, 2, 3, 4, 5, 6, 99]), Some(8));
        // Code 2: frames of 1 and 2 bytes.
        assert_eq!(self_delimited_len(&[0b10, 1, 2, 7, 8, 9, 99]), Some(6));
        // Code 3 CBR, 2 frames of 2 bytes, 1 byte of padding.
        assert_eq!(self_delimited_len(&[0b11, 0x42, 1, 2, 1, 1, 2, 2, 0, 99]), Some(9));
        // Code 3 VBR, 2 frames of 1 and 3 bytes.
        assert_eq!(self_delimited_len(&[0b11, 0x82, 1, 3, 5, 6, 6, 6, 99]), Some(8));
        // A two-byte length: 252 + 4 * 1 = 256.
        let mut p = vec![0u8, 252, 1];
        p.extend(vec![0; 256]);
        assert_eq!(self_delimited_len(&p), Some(259));
        assert_eq!(to_self_delimited(&[0u8; 257]).unwrap()[..3], [0, 252, 1]);
        // Truncated.
        assert_eq!(self_delimited_len(&[0, 5, 1]), None);
        assert_eq!(self_delimited_len(&[]), None);
    }
}
