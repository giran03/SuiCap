//! One preview frame of a clip: `ffmpeg.exe` grabs it as a PNG, returned as base64.

use std::{
    path::Path,
    sync::{Condvar, Mutex},
    time::Duration,
};

use super::tools;
use crate::clips::base64;

const WIDTH: u32 = 240;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Thumbnail jobs running at once, so a long strip of pieces cannot start dozens of ffmpegs.
pub const MAX_JOBS: usize = 4;

/// A counting semaphore (a permit is released when the guard drops).
pub struct Semaphore {
    free: Mutex<usize>,
    freed: Condvar,
}

pub struct Permit<'a>(&'a Semaphore);

impl Semaphore {
    pub const fn new(n: usize) -> Self {
        Self {
            free: Mutex::new(n),
            freed: Condvar::new(),
        }
    }

    pub fn acquire(&self) -> Permit<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.freed.notify_one();
    }
}

static SLOTS: Semaphore = Semaphore::new(MAX_JOBS);

/// A PNG about 240 px wide of the frame at `time_s`, or `None` when the time is past the
/// end of the clip and no frame comes out.
pub fn thumbnail(path: &Path, time_s: f64) -> Result<Option<String>, String> {
    if !time_s.is_finite() || time_s < 0.0 {
        return Err("The time must be zero or more.".into());
    }
    let mut cmd = tools::command_with_flags(tools::BELOW_NORMAL_PRIORITY_CLASS)
        .ok_or_else(|| "ffmpeg.exe was not found next to the app.".to_string())?;
    cmd.args(["-v", "error", "-nostdin"])
        .args(tools::INPUT_GUARD)
        .args(["-ss", &format!("{time_s:.3}"), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf", &format!("scale={WIDTH}:-2")])
        .args(["-f", "image2pipe", "-c:v", "png", "-"]);
    let _permit = SLOTS.acquire();
    let out = tools::output_with_timeout(&mut cmd, TIMEOUT).map_err(|e| format!("Could not run ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err("The frame could not be read.".into());
    }
    Ok((out.stdout.len() > 8).then(|| base64(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_times_before_running_anything() {
        assert!(thumbnail(Path::new("x.mp4"), -1.0).is_err());
        assert!(thumbnail(Path::new("x.mp4"), f64::NAN).is_err());
    }

    #[test]
    fn the_semaphore_never_lets_more_than_n_through() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEM: Semaphore = Semaphore::new(2);
        static NOW: AtomicUsize = AtomicUsize::new(0);
        static PEAK: AtomicUsize = AtomicUsize::new(0);
        let hs: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let _p = SEM.acquire();
                    let n = NOW.fetch_add(1, Ordering::SeqCst) + 1;
                    PEAK.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    NOW.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert!(PEAK.load(Ordering::SeqCst) <= 2);
    }

    /// A text playlist named `.mp4` must be refused by ffmpeg and by the native probe.
    #[test]
    #[ignore]
    fn playlists_disguised_as_mp4_are_refused() {
        let dir = std::env::temp_dir().join(format!("suicap-fake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = crate::edit::testutil::make_clip("fake-target", "mp4");
        let target = real.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
        for (name, body) in [
            ("concat.mp4", format!("ffconcat version 1.0\nfile '{target}'\n")),
            (
                "hls.mp4",
                "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nhttp://127.0.0.1:9/x.ts\n#EXT-X-ENDLIST\n".to_string(),
            ),
        ] {
            let fake = dir.join(name);
            std::fs::write(&fake, body).unwrap();
            assert!(thumbnail(&fake, 0.0).is_err(), "{name}: ffmpeg opened a playlist");
            assert!(
                crate::edit::probe::probe(&fake).is_err(),
                "{name}: probe opened a playlist"
            );
            assert!(crate::edit::compat::signature(&fake).is_err(), "{name}");
        }
        std::fs::remove_dir_all(real.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Needs the vendored ffmpeg: `cargo test -p suicap-core thumb -- --ignored`.
    #[test]
    #[ignore]
    fn grabs_a_png_from_the_middle_of_a_clip() {
        let clip = crate::edit::testutil::make_clip("thumb", "mp4");
        let b64 = thumbnail(&clip, 2.0).unwrap().expect("a frame");
        assert!(
            b64.starts_with("iVBORw0KGgo"),
            "PNG signature in base64: {}",
            &b64[..20]
        );
        assert!(thumbnail(&clip, 100.0).unwrap().is_none(), "past the end");
        std::fs::remove_dir_all(clip.parent().unwrap()).unwrap();
    }
}
