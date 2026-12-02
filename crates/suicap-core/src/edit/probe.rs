//! Native media probe through libavformat (no ffprobe).

use std::{
    ffi::{CStr, c_char},
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

use ffmpeg_sys_next as ffi;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct AudioTrack {
    /// Stream index inside the file.
    pub index: u32,
    /// 0-based position among the audio streams.
    pub position: usize,
    pub codec: String,
    /// From the "title" or "handler_name" tag; empty when there is none.
    pub title: String,
    pub channels: u32,
    pub sample_rate: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub container: String,
    /// Seconds.
    pub duration: f64,
    pub fps: f64,
    pub fps_num: i32,
    pub fps_den: i32,
    pub total_frames: u64,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio: Vec<AudioTrack>,
}

/// # Safety
/// `p` must be null or a valid NUL-terminated string.
unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: caller guarantees a valid C string.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// # Safety
/// `d` must be null or a valid dictionary.
unsafe fn tag(d: *mut ffi::AVDictionary, key: &CStr) -> String {
    // SAFETY: caller guarantees the dictionary; the entry value is a C string.
    unsafe {
        let e = ffi::av_dict_get(d, key.as_ptr(), std::ptr::null(), 0);
        if e.is_null() { String::new() } else { cstr((*e).value) }
    }
}

/// Container label for the UI: the file extension when it names a known media type,
/// else libavformat's first format name.
fn container_name(path: &Path, fmt: &str) -> String {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "m4a" | "mka" | "mov" => ext,
        _ => fmt.split(',').next().unwrap_or("").to_string(),
    }
}

/// The frame rate as a reduced pair, preferring the average and falling back to the
/// "real base" rate; `None` when neither is usable.
fn pick_rate(avg: (i32, i32), real: (i32, i32)) -> Option<(i32, i32)> {
    [avg, real].into_iter().find(|&(n, d)| n > 0 && d > 0)
}

/// `nb_frames` when the container knows it, else the length times the rate.
fn frame_count(nb_frames: i64, duration: f64, fps: f64) -> u64 {
    if nb_frames > 0 {
        nb_frames as u64
    } else {
        (duration * fps).round().max(0.0) as u64
    }
}

/// Cache key: a rewritten file changes its modified time or length, so it misses.
type Stamp = (PathBuf, SystemTime, u64);

/// Every size estimate re-plans the edit and would otherwise reopen every source file.
const CACHE_CAP: usize = 64;

static CACHE: Mutex<Vec<(Stamp, MediaInfo)>> = Mutex::new(Vec::new());

/// Probes `path`, reusing a previous result while the file is unchanged. The key is the
/// path as given (the result echoes it), so no canonicalisation is needed.
pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    // No readable stamp (e.g. a missing file): probe directly so the error is unchanged.
    let Ok(meta) = std::fs::metadata(path) else {
        return probe_uncached(path);
    };
    let Ok(modified) = meta.modified() else {
        return probe_uncached(path);
    };
    let stamp = (path.to_path_buf(), modified, meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cached(&mut cache, stamp, CACHE_CAP, || probe_uncached(path))
}

/// Looks `stamp` up in `cache`, else runs `run` and stores a success. When full, the
/// oldest entry is dropped. Errors are never stored so a fixed file is retried.
fn cached(
    cache: &mut Vec<(Stamp, MediaInfo)>,
    stamp: Stamp,
    cap: usize,
    run: impl FnOnce() -> Result<MediaInfo, String>,
) -> Result<MediaInfo, String> {
    if let Some((_, info)) = cache.iter().find(|(k, _)| *k == stamp) {
        return Ok(info.clone());
    }
    let info = run()?;
    // A stale entry for the same path (older stamp) is dead weight.
    cache.retain(|(k, _)| k.0 != stamp.0);
    if cache.len() >= cap {
        cache.remove(0);
    }
    cache.push((stamp, info.clone()));
    Ok(info)
}

fn probe_uncached(path: &Path) -> Result<MediaInfo, String> {
    let ctx = super::open(path)?;
    // SAFETY: `ctx` is an open, stream-probed input owned by the guard; every pointer read
    // below belongs to it and lives until the guard drops at the end of this function.
    unsafe {
        let fmt = &*ctx.0;
        let nb = fmt.nb_streams as usize;
        let stream = |i: usize| &**fmt.streams.add(i);
        let video_idx = (0..nb)
            .find(|&i| {
                let s = stream(i);
                (*s.codecpar).codec_type == ffi::AVMediaType::AVMEDIA_TYPE_VIDEO
                    && s.disposition & ffi::AV_DISPOSITION_ATTACHED_PIC == 0
            })
            .ok_or_else(|| "the file has no video".to_string())?;
        let v = stream(video_idx);
        let vpar = &*v.codecpar;

        let (num, den) = pick_rate(
            (v.avg_frame_rate.num, v.avg_frame_rate.den),
            (v.r_frame_rate.num, v.r_frame_rate.den),
        )
        .unwrap_or((0, 1));
        let fps = if den > 0 { num as f64 / den as f64 } else { 0.0 };

        let duration = if fmt.duration != ffi::AV_NOPTS_VALUE && fmt.duration > 0 {
            fmt.duration as f64 / ffi::AV_TIME_BASE as f64
        } else if v.duration != ffi::AV_NOPTS_VALUE && v.duration > 0 && v.time_base.den > 0 {
            v.duration as f64 * v.time_base.num as f64 / v.time_base.den as f64
        } else {
            0.0
        };

        let mut audio = Vec::new();
        for i in 0..nb {
            let s = stream(i);
            let par = &*s.codecpar;
            if par.codec_type != ffi::AVMediaType::AVMEDIA_TYPE_AUDIO {
                continue;
            }
            let mut title = tag(s.metadata, c"title");
            if title.is_empty() {
                title = tag(s.metadata, c"handler_name");
            }
            audio.push(AudioTrack {
                index: i as u32,
                position: audio.len(),
                codec: cstr(ffi::avcodec_get_name(par.codec_id)),
                title,
                channels: par.ch_layout.nb_channels.max(0) as u32,
                sample_rate: par.sample_rate.max(0) as u32,
            });
        }

        let iformat = if fmt.iformat.is_null() {
            String::new()
        } else {
            cstr((*fmt.iformat).name)
        };
        Ok(MediaInfo {
            path: path.to_path_buf(),
            container: container_name(path, &iformat),
            duration,
            fps,
            fps_num: num,
            fps_den: den,
            total_frames: frame_count(v.nb_frames, duration, fps),
            width: vpar.width.max(0) as u32,
            height: vpar.height.max(0) as u32,
            video_codec: cstr(ffi::avcodec_get_name(vpar.codec_id)),
            audio,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::edit::{testutil::make_clip, tools};

    #[test]
    fn rate_prefers_average_then_real_base() {
        assert_eq!(pick_rate((60, 1), (30, 1)), Some((60, 1)));
        assert_eq!(pick_rate((0, 0), (30000, 1001)), Some((30000, 1001)));
        assert_eq!(pick_rate((0, 1), (0, 0)), None);
    }

    #[test]
    fn frame_count_uses_nb_frames_or_estimates() {
        assert_eq!(frame_count(120, 99.0, 60.0), 120);
        assert_eq!(frame_count(0, 2.0, 30.0), 60);
        assert_eq!(frame_count(0, 0.0, 30.0), 0);
    }

    #[test]
    fn container_label_follows_known_extensions() {
        assert_eq!(container_name(Path::new("a.MKV"), "matroska,webm"), "mkv");
        assert_eq!(container_name(Path::new("a.bin"), "mov,mp4,m4a"), "mov");
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(probe(Path::new("Z:/definitely/not/here.mp4")).is_err());
    }

    fn info(name: &str) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from(name),
            container: "mp4".into(),
            duration: 1.0,
            fps: 30.0,
            fps_num: 30,
            fps_den: 1,
            total_frames: 30,
            width: 320,
            height: 240,
            video_codec: "h264".into(),
            audio: Vec::new(),
        }
    }

    fn stamp(name: &str, secs: u64, len: u64) -> Stamp {
        (
            PathBuf::from(name),
            SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            len,
        )
    }

    #[test]
    fn cache_hit_skips_the_probe() {
        let mut cache = Vec::new();
        let first = cached(&mut cache, stamp("a", 1, 10), 4, || Ok(info("a"))).unwrap();
        let again = cached(&mut cache, stamp("a", 1, 10), 4, || panic!("reprobed")).unwrap();
        assert_eq!(first.path, again.path);
    }

    #[test]
    fn changed_mtime_or_length_misses() {
        let mut cache = Vec::new();
        cached(&mut cache, stamp("a", 1, 10), 4, || Ok(info("a"))).unwrap();
        for changed in [stamp("a", 2, 10), stamp("a", 2, 11)] {
            let mut ran = false;
            cached(&mut cache, changed, 4, || {
                ran = true;
                Ok(info("a"))
            })
            .unwrap();
            assert!(ran);
        }
        assert_eq!(cache.len(), 1, "stale stamps for one path are replaced");
    }

    #[test]
    fn errors_are_not_cached() {
        let mut cache = Vec::new();
        assert!(cached(&mut cache, stamp("a", 1, 10), 4, || Err("bad".into())).is_err());
        assert!(cache.is_empty());
        assert!(cached(&mut cache, stamp("a", 1, 10), 4, || Ok(info("a"))).is_ok());
    }

    #[test]
    fn cache_is_bounded_and_drops_the_oldest() {
        let mut cache = Vec::new();
        for i in 0..5 {
            let name = format!("f{i}");
            cached(&mut cache, stamp(&name, 1, 1), 3, || Ok(info(&name))).unwrap();
        }
        assert_eq!(cache.len(), 3);
        assert_eq!(cache[0].0.0, PathBuf::from("f2"));
    }

    /// Needs the vendored ffmpeg: `cargo test -p suicap-core edit -- --ignored`.
    #[test]
    #[ignore]
    fn probes_a_generated_clip() {
        for ext in ["mp4", "mkv"] {
            let clip = make_clip(&format!("probe-{ext}"), ext);
            let info = probe(&clip).unwrap();
            assert_eq!((info.width, info.height), (320, 240));
            assert_eq!(info.video_codec, "h264");
            assert_eq!((info.fps_num, info.fps_den), (30, 1));
            assert!((info.duration - 4.0).abs() < 0.2, "duration {}", info.duration);
            assert!((115..=125).contains(&info.total_frames), "frames {}", info.total_frames);
            assert_eq!(info.container, ext);
            assert_eq!(info.audio.len(), 2);
            assert_eq!(info.audio[1].position, 1);
            assert_eq!(info.audio[0].title, "Mix");
            assert_eq!(info.audio[1].title, "Mic");
            assert_eq!(info.audio[0].codec, "aac");
            assert_eq!(info.audio[0].sample_rate, 44100);
            std::fs::remove_dir_all(clip.parent().unwrap()).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn audio_only_file_is_rejected() {
        let dir = std::env::temp_dir().join(format!("suicap-edit-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("a.m4a");
        let ok = tools::command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-c:a",
                "aac",
            ])
            .arg(&out)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        assert!(probe(&out).unwrap_err().contains("no video"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
