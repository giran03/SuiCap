//! Keyframe times of a video over a time window, read from packet flags (no ffprobe).

use std::path::Path;

use ffmpeg_sys_next as ffi;

/// Packets read before giving up (a safety net for odd files).
const MAX_PACKETS: usize = 200_000;
/// Slack when deciding whether a key sits at the time asked for.
const EPS: f64 = 0.0005;

struct Pkt(*mut ffi::AVPacket);

impl Drop for Pkt {
    fn drop(&mut self) {
        // SAFETY: owned packet from av_packet_alloc (freeing null is fine).
        unsafe { ffi::av_packet_free(&mut self.0) };
    }
}

/// Seconds of the video keyframes from the one at or before `start_s` up to `end_s`,
/// sorted and without duplicates.
pub fn keyframes_between(path: &Path, start_s: f64, end_s: f64) -> Result<Vec<f64>, String> {
    if !(start_s.is_finite() && end_s.is_finite()) || end_s <= start_s {
        return Err("choose an end after the start".into());
    }
    let ctx = super::open(path)?;
    // SAFETY: `ctx` is an open, stream-probed input owned by the guard; the stream and
    // packet pointers below belong to it / to `pkt` and stay valid for this scope.
    unsafe {
        let nb = (*ctx.0).nb_streams as usize;
        let video = (0..nb)
            .find(|&i| (*(*(*(*ctx.0).streams.add(i))).codecpar).codec_type == ffi::AVMediaType::AVMEDIA_TYPE_VIDEO)
            .ok_or_else(|| "the file has no video".to_string())?;
        let tb = (*(*(*ctx.0).streams.add(video))).time_base;
        if tb.num <= 0 || tb.den <= 0 {
            return Err("the video has no time base".into());
        }
        let secs = |ts: i64| ts as f64 * tb.num as f64 / tb.den as f64;

        // Jump to the keyframe at or before the start; failure just means a read from 0.
        let seek = ffi::av_rescale_q(
            (start_s.max(0.0) * 1e6) as i64,
            ffi::AVRational { num: 1, den: 1_000_000 },
            tb,
        );
        let _ = ffi::av_seek_frame(ctx.0, video as i32, seek, ffi::AVSEEK_FLAG_BACKWARD);

        let pkt = Pkt(ffi::av_packet_alloc());
        if pkt.0.is_null() {
            return Err("out of memory".into());
        }
        let mut keys: Vec<f64> = Vec::new();
        for _ in 0..MAX_PACKETS {
            if ffi::av_read_frame(ctx.0, pkt.0) < 0 {
                break; // end of file or a read error: what we have is what the file offers
            }
            let p = &*pkt.0;
            let stamp = if p.pts != ffi::AV_NOPTS_VALUE { p.pts } else { p.dts };
            let is_video = p.stream_index as usize == video;
            let is_key = p.flags & ffi::AV_PKT_FLAG_KEY != 0;
            let usable = is_video && stamp != ffi::AV_NOPTS_VALUE;
            let t = if usable { secs(stamp) } else { 0.0 };
            ffi::av_packet_unref(pkt.0);
            if !usable {
                continue;
            }
            if t > end_s {
                break;
            }
            if is_key {
                keys.push(t);
            }
        }
        keys.sort_by(|a, b| a.total_cmp(b));
        keys.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        Ok(keys)
    }
}

/// How far `t` sits after the last keyframe at or before it (`keys` sorted): the extra
/// footage a lossless cut starting at `t` pulls in. 0 when there is no such key.
pub fn lead_in(keys: &[f64], t: f64) -> f64 {
    keys.iter()
        .rev()
        .find(|&&k| k <= t + EPS)
        .map_or(0.0, |&k| (t - k).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::testutil::make_clip;

    #[test]
    fn lead_in_is_distance_to_previous_key() {
        let keys = [0.0, 1.0, 2.0, 3.0];
        assert!((lead_in(&keys, 2.4) - 0.4).abs() < 1e-9);
        assert_eq!(lead_in(&keys, 2.0), 0.0);
        assert_eq!(lead_in(&keys, 1.9996), 0.0); // within tolerance of the key at 2.0
    }

    #[test]
    fn lead_in_with_no_earlier_key_is_zero() {
        assert_eq!(lead_in(&[], 5.0), 0.0);
        assert_eq!(lead_in(&[3.0, 4.0], 2.0), 0.0);
    }

    #[test]
    fn lead_in_accepts_a_key_just_after_t() {
        // 0.0004 s past t is within the tolerance, so the lead-in is clamped to 0.
        assert_eq!(lead_in(&[0.0, 2.0004], 2.0), 0.0);
    }

    #[test]
    fn bad_ranges_are_rejected() {
        let p = Path::new("whatever.mp4");
        assert!(keyframes_between(p, 5.0, 5.0).is_err());
        assert!(keyframes_between(p, 5.0, 1.0).is_err());
        assert!(keyframes_between(p, f64::NAN, 1.0).is_err());
    }

    /// Needs the vendored ffmpeg: `cargo test -p suicap-core edit -- --ignored`.
    #[test]
    #[ignore]
    fn finds_one_second_gop_keys() {
        let clip = make_clip("keys", "mp4");
        let keys = keyframes_between(&clip, 1.5, 3.2).unwrap();
        // The key at or before 1.5 (1.0) is included, nothing after the end.
        assert!(
            keys.contains(&1.0) || keys.iter().any(|k| (k - 1.0).abs() < 0.001),
            "{keys:?}"
        );
        assert!(keys.iter().any(|k| (k - 2.0).abs() < 0.001), "{keys:?}");
        assert!(keys.iter().any(|k| (k - 3.0).abs() < 0.001), "{keys:?}");
        assert!(keys.iter().all(|&k| k <= 3.2));
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        assert!((lead_in(&keys, 2.4) - 0.4).abs() < 0.01);
        assert!(keyframes_between(&clip, 0.0, 4.0).unwrap().len() >= 4);
        std::fs::remove_dir_all(clip.parent().unwrap()).unwrap();
    }
}
