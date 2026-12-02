//! Loudness curve of one audio track, for the timeline.
//!
//! `ffmpeg.exe` decodes the track to 2 kHz mono PCM, reduced here to one RMS value per
//! bucket. Different tracks decode side by side (a recording's tracks finish about three
//! times sooner than one after another); asking for the same track again replaces the
//! decode still running.

use std::{
    collections::HashMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::super::{thumb::Semaphore, tools};

/// Plenty for a loudness envelope, and cheap to move through a pipe.
pub const SAMPLE_RATE: u32 = 2000;
pub const MIN_BUCKETS: usize = 100;
pub const MAX_BUCKETS: usize = 4000;
/// Decodes running at once. SuiCap records up to five or six tracks.
const MAX_JOBS: usize = 6;
static SLOTS: Semaphore = Semaphore::new(MAX_JOBS);
const READ_CHUNK: usize = 64 * 1024;
/// A decode that runs longer than this is killed.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Accumulates RMS per bucket as samples stream in.
pub struct RmsBuckets {
    sum_squares: Vec<f64>,
    counts: Vec<u64>,
    samples_per_bucket: f64,
    seen: u64,
}

impl RmsBuckets {
    pub fn new(buckets: usize, total_samples: u64) -> Self {
        let buckets = buckets.max(1);
        Self {
            sum_squares: vec![0.0; buckets],
            counts: vec![0; buckets],
            samples_per_bucket: (total_samples as f64 / buckets as f64).max(1.0),
            seen: 0,
        }
    }

    pub fn push(&mut self, samples: &[i16]) {
        let last = self.sum_squares.len() - 1;
        for &s in samples {
            let idx = ((self.seen as f64 / self.samples_per_bucket) as usize).min(last);
            let v = f64::from(s) / 32768.0;
            self.sum_squares[idx] += v * v;
            self.counts[idx] += 1;
            self.seen += 1;
        }
    }

    pub fn finish(self) -> Vec<f32> {
        self.sum_squares
            .iter()
            .zip(&self.counts)
            .map(|(sum, &n)| if n == 0 { 0.0 } else { (sum / n as f64).sqrt() as f32 })
            .collect()
    }
}

/// Which track of which file a decode is for.
type Key = (PathBuf, usize);

/// The decodes currently running.
#[derive(Default)]
pub struct WaveformState(Mutex<HashMap<Key, Arc<Mutex<Child>>>>);

fn le_samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// RMS (0..1) per bucket for audio position `position` of `path`. Replaces, and so cancels,
/// a decode of the same track still running in `state`.
pub fn compute(
    state: &WaveformState,
    path: &Path,
    position: usize,
    duration: f64,
    buckets: usize,
) -> Result<Vec<f32>, String> {
    if duration <= 0.0 {
        return Err("The file has no duration.".into());
    }
    if !(MIN_BUCKETS..=MAX_BUCKETS).contains(&buckets) {
        return Err(format!("buckets must be between {MIN_BUCKETS} and {MAX_BUCKETS}"));
    }
    let _slot = SLOTS.acquire();
    let mut cmd = tools::command_with_flags(tools::BELOW_NORMAL_PRIORITY_CLASS)
        .ok_or_else(|| "ffmpeg.exe was not found next to the app.".to_string())?;
    let mut child = cmd
        .args(["-v", "error", "-nostdin"])
        .args(tools::INPUT_GUARD)
        .args(["-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{position}")])
        .args(["-vn", "-ac", "1", "-ar", &SAMPLE_RATE.to_string(), "-f", "s16le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not run ffmpeg: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("ffmpeg produced no output pipe.")?;

    let mine = Arc::new(Mutex::new(child));
    let key: Key = (path.to_path_buf(), position);
    let previous = state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key.clone(), mine.clone());
    if let Some(previous) = previous {
        let _ = previous.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }

    // Kills the decode when it runs past the limit.
    let done = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let (done, child) = (done.clone(), mine.clone());
        std::thread::spawn(move || {
            let deadline = Instant::now() + TIMEOUT;
            while !done.load(Ordering::Relaxed) {
                if Instant::now() >= deadline {
                    let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let mut acc = RmsBuckets::new(buckets, (duration * f64::from(SAMPLE_RATE)) as u64);
    let mut buf = vec![0u8; READ_CHUNK];
    let mut carry: Option<u8> = None;
    let read = loop {
        match stdout.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                let mut bytes = Vec::with_capacity(n + 1);
                bytes.extend(carry.take());
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() % 2 == 1 {
                    carry = bytes.pop();
                }
                acc.push(&le_samples(&bytes));
            }
            Err(e) => break Err(e.to_string()),
        }
    };
    if read.is_err() {
        let _ = mine.lock().unwrap_or_else(|e| e.into_inner()).kill();
    }
    let status = mine.lock().unwrap_or_else(|e| e.into_inner()).wait();
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    let mut running = state.0.lock().unwrap_or_else(|e| e.into_inner());
    if running.get(&key).is_some_and(|c| Arc::ptr_eq(c, &mine)) {
        running.remove(&key);
    }
    drop(running);
    read?;
    if !status.map_err(|e| e.to_string())?.success() {
        return Err("The audio could not be read, or a newer request replaced this one.".into());
    }
    Ok(acc.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_signal_has_that_rms_in_every_bucket() {
        let mut b = RmsBuckets::new(4, 8);
        b.push(&[16384; 8]);
        for v in b.finish() {
            assert!((v - 0.5).abs() < 1e-6, "{v}");
        }
    }

    #[test]
    fn silence_and_sound_land_in_their_own_buckets() {
        let mut b = RmsBuckets::new(2, 4);
        b.push(&[0, 0, 32767, -32768]);
        let out = b.finish();
        assert_eq!(out[0], 0.0);
        assert!(out[1] > 0.99);
    }

    #[test]
    fn extra_samples_fold_into_the_last_bucket_and_empty_buckets_are_silent() {
        let mut b = RmsBuckets::new(3, 3);
        b.push(&[16384, 16384, 16384, 16384]);
        assert_eq!(b.finish().len(), 3);
        assert_eq!(RmsBuckets::new(5, 1).finish(), vec![0.0; 5]);
    }

    #[test]
    fn decodes_little_endian_pairs_and_ignores_a_dangling_byte() {
        assert_eq!(le_samples(&[0x00, 0x40, 0xff, 0xff, 0x01]), vec![16384, -1]);
    }

    #[test]
    fn rejects_bad_requests_before_starting_anything() {
        let s = WaveformState::default();
        assert!(compute(&s, Path::new("x.mp4"), 0, 0.0, 200).is_err());
        assert!(
            compute(&s, Path::new("x.mp4"), 0, 5.0, 10)
                .unwrap_err()
                .contains("buckets")
        );
        assert!(compute(&s, Path::new("x.mp4"), 0, 5.0, 5000).is_err());
    }

    #[test]
    #[ignore]
    fn tracks_of_one_file_decode_side_by_side() {
        let dir = std::env::temp_dir().join(format!("suicap-wave-par-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.mkv");
        let made = tools::command()
            .unwrap()
            .args(["-y", "-f", "lavfi", "-i", "sine=f=440:d=20"])
            .args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono:d=20"])
            .args(["-map", "0:a", "-map", "1:a"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let state = WaveformState::default();
        let (loud, quiet) = std::thread::scope(|s| {
            let a = s.spawn(|| compute(&state, &path, 0, 20.0, 200));
            let b = s.spawn(|| compute(&state, &path, 1, 20.0, 200));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(loud.unwrap()[100] > 0.05);
        assert!(quiet.unwrap()[100] < 0.01);
        assert!(state.0.lock().unwrap().is_empty(), "finished decodes are forgotten");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Needs the vendored ffmpeg: `cargo test -p suicap-core waveform -- --ignored`.
    #[test]
    #[ignore]
    fn measures_a_real_clip_with_a_loud_half_and_a_silent_half() {
        let dir = std::env::temp_dir().join(format!("suicap-wave-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wave.mkv");
        let made = tools::command()
            .unwrap()
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=2",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=mono:d=2",
            ])
            .args(["-filter_complex", "[0:a][1:a]concat=n=2:v=0:a=1[a]", "-map", "[a]"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let out = compute(&WaveformState::default(), &path, 0, 4.0, 200).unwrap();
        assert_eq!(out.len(), 200, "one value per bucket");
        // ffmpeg's sine source peaks at 1/8 full scale, so its RMS is about 0.088.
        assert!(out[10] > 0.05 && out[90] > 0.05, "{:?}", &out[..100]);
        assert!(out[110] < 0.01 && out[190] < 0.01, "{:?}", &out[100..]);
        assert!(
            compute(&WaveformState::default(), &path, 3, 4.0, 200).is_err(),
            "no such track"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
