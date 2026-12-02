//! Per-track audio files for the editor's live preview.
//!
//! A `<video>` element plays one audio track, but the editor mixes several. Each audio
//! stream is pulled out once into a small cached file the page can play: Opus becomes
//! `.webm` and AAC `.m4a` by native stream copy, and any other codec is transcoded to AAC
//! with `ffmpeg.exe`. Cache folders are keyed by path, size and modification time, and
//! folders nobody used for two days are removed.

use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    ffi::CStr,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use ffmpeg_sys_next as ffi;
use serde::Serialize;

use super::{
    lossless::{add_copy_stream, alloc_out, new_packet, path_c, start_output},
    probe::{self, AudioTrack},
    tools,
};
use crate::mux::{OutFormat, check, replace_file};

const STALE_AFTER: Duration = Duration::from_secs(2 * 24 * 60 * 60);
const TRANSCODE_BITRATE: &str = "128k";
const TRANSCODE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// One preview file per audio stream.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackFile {
    pub position: usize,
    /// Stream index inside the source.
    pub index: u32,
    pub title: String,
    /// Plain path, ready for `convertFileSrc`.
    pub file: PathBuf,
}

/// One lock per cache folder, so two requests for the same file never share a `.tmp`
/// while requests for different files do not wait for each other.
static LOCKS: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);

fn key_lock(key: &str) -> Arc<Mutex<()>> {
    let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    map.get_or_insert_with(HashMap::new)
        .entry(key.to_string())
        .or_default()
        .clone()
}

/// Cache folders may hold this much in total; older ones go first.
pub const CACHE_CAP_BYTES: u64 = 2 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Stream copy into WebM (Opus).
    Webm,
    /// Stream copy into an MP4-family `.m4a` (AAC).
    M4aCopy,
    /// Transcode to AAC with ffmpeg.exe.
    M4aTranscode,
}

impl Plan {
    fn for_codec(codec: &str) -> Plan {
        match codec {
            "opus" => Plan::Webm,
            "aac" => Plan::M4aCopy,
            _ => Plan::M4aTranscode,
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Plan::Webm => "webm",
            _ => "m4a",
        }
    }
}

/// A folder name that changes when the file does.
fn cache_key(path: &Path) -> String {
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut h);
        if let Some(t) = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        {
            t.as_secs().hash(&mut h);
        }
    }
    format!("{:016x}", h.finish())
}

fn track_path(dir: &Path, position: usize, plan: Plan) -> PathBuf {
    dir.join(format!("track-{position}.{}", plan.ext()))
}

fn partial(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

/// Last time a file in `dir` was written or used (the folder itself when it is empty).
fn last_used(dir: &Path) -> Option<SystemTime> {
    let own = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    let newest = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.metadata().and_then(|m| m.modified()).ok())
        .max();
    newest.or(own)
}

/// Removes cache folders other than `keep` that nobody used for two days.
pub fn prune(cache_root: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let old = last_used(&path)
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        if path != keep && path.is_dir() && old {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

/// Deletes the least recently used cache folders until the cache fits in `cap` bytes.
/// The folder in `keep` is never deleted.
pub fn enforce_cap(cache_root: &Path, keep: &Path, cap: u64) {
    let Ok(entries) = std::fs::read_dir(cache_root) else {
        return;
    };
    let mut dirs: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .map(|p| (last_used(&p).unwrap_or(SystemTime::UNIX_EPOCH), dir_size(&p), p))
        .collect();
    let mut total: u64 = dirs.iter().map(|d| d.1).sum();
    dirs.sort_by_key(|d| d.0);
    for (_, size, path) in dirs {
        if total <= cap {
            break;
        }
        if path != keep && std::fs::remove_dir_all(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// Marks cached files as used now, so pruning keeps a folder that is still in use.
fn touch(files: &[PathBuf]) {
    let now = SystemTime::now();
    for f in files {
        if let Ok(h) = std::fs::OpenOptions::new().write(true).open(f) {
            let _ = h.set_modified(now);
        }
    }
}

/// An output of the single native pass.
struct NativeOut {
    out: OutFormat,
    in_idx: usize,
    target: PathBuf,
}

/// Stream-copies the given input streams into their own files in one pass over `path`.
fn extract_native(path: &Path, jobs: &[(usize, Plan, PathBuf)]) -> Result<(), String> {
    if jobs.is_empty() {
        return Ok(());
    }
    let inp = super::open(path)?;
    let mut outs: Vec<NativeOut> = Vec::with_capacity(jobs.len());
    // SAFETY: libavformat stream copy. The input and every output are RAII guards (an
    // `OutFormat` removes its `.tmp` unless finished); packets are owned by guards until
    // the muxer takes them. Stream pointers belong to the contexts, alive for this block.
    unsafe {
        let nb = (*inp.0).nb_streams as usize;
        for (in_idx, plan, target) in jobs {
            if *in_idx >= nb {
                return Err("that audio stream does not exist".into());
            }
            let tmp = partial(target);
            let ctmp = path_c(&tmp)?;
            let fmt: &CStr = if *plan == Plan::Webm { c"webm" } else { c"mp4" };
            let out = alloc_out(fmt, &tmp, &ctmp)?;
            add_copy_stream(&out, *(*inp.0).streams.add(*in_idx), false)?;
            start_output(&out, &ctmp, *plan != Plan::Webm)?;
            outs.push(NativeOut {
                out,
                in_idx: *in_idx,
                target: target.clone(),
            });
        }
        let pkt = new_packet()?;
        loop {
            let ret = ffi::av_read_frame(inp.0, pkt.0);
            if ret == ffi::AVERROR_EOF {
                break;
            }
            check("av_read_frame", ret).map_err(|e| e.to_string())?;
            let idx = (*pkt.0).stream_index as usize;
            if let Some(o) = outs.iter().find(|o| o.in_idx == idx) {
                let in_tb = (**(*inp.0).streams.add(idx)).time_base;
                let out_tb = (**(*o.out.fmt).streams).time_base;
                ffi::av_packet_rescale_ts(pkt.0, in_tb, out_tb);
                (*pkt.0).stream_index = 0;
                (*pkt.0).pos = -1;
                let w = ffi::av_interleaved_write_frame(o.out.fmt, pkt.0);
                check("av_interleaved_write_frame", w).map_err(|e| e.to_string())?;
            }
            ffi::av_packet_unref(pkt.0);
        }
        for o in &mut outs {
            check("av_write_trailer", ffi::av_write_trailer(o.out.fmt)).map_err(|e| e.to_string())?;
            o.out.close();
            replace_file(&partial(&o.target), &o.target).map_err(|e| e.to_string())?;
            o.out.finished = true;
        }
    }
    Ok(())
}

/// Removes `.tmp` files on every exit path.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// One `ffmpeg.exe` run that transcodes every listed position to AAC `.m4a`.
fn extract_ffmpeg(path: &Path, jobs: &[(usize, PathBuf)]) -> Result<(), String> {
    if jobs.is_empty() {
        return Ok(());
    }
    let mut cmd = tools::command_with_flags(tools::BELOW_NORMAL_PRIORITY_CLASS)
        .ok_or_else(|| "ffmpeg.exe was not found next to the app, so this audio cannot be previewed.".to_string())?;
    cmd.args(["-v", "error", "-nostdin", "-y"])
        .args(tools::INPUT_GUARD)
        .args(["-i"])
        .arg(path);
    let cleanup = Cleanup(jobs.iter().map(|(_, t)| partial(t)).collect());
    for (position, target) in jobs {
        cmd.args([
            "-map",
            &format!("0:a:{position}"),
            "-vn",
            "-c:a",
            "aac",
            "-b:a",
            TRANSCODE_BITRATE,
        ])
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(partial(target));
    }
    let out =
        tools::output_with_timeout(&mut cmd, TRANSCODE_TIMEOUT).map_err(|e| format!("Could not run ffmpeg: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        return Err(format!(
            "The audio could not be converted: {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" ")
        ));
    }
    for (_, target) in jobs {
        replace_file(&partial(target), target).map_err(|e| e.to_string())?;
    }
    drop(cleanup);
    Ok(())
}

fn ready(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() > 0)
}

/// Extracts (or finds in the cache) one file per audio stream of `path`.
pub fn prepare(path: &Path, cache_root: &Path) -> Result<Vec<TrackFile>, String> {
    let info = probe::probe(path)?;
    if info.audio.is_empty() {
        return Ok(Vec::new());
    }
    let key = cache_key(path);
    let lock = key_lock(&key);
    let _busy = lock.lock().unwrap_or_else(|e| e.into_inner());
    let dir = cache_root.join(&key);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create the preview cache: {e}"))?;
    prune(cache_root, &dir);

    let plans: Vec<(&AudioTrack, Plan)> = info.audio.iter().map(|t| (t, Plan::for_codec(&t.codec))).collect();
    let missing = |(t, p): &&(&AudioTrack, Plan)| !ready(&track_path(&dir, t.position, *p));
    let todo: Vec<&(&AudioTrack, Plan)> = plans.iter().filter(missing).collect();
    if !todo.is_empty() {
        let native: Vec<(usize, Plan, PathBuf)> = todo
            .iter()
            .filter(|(_, p)| *p != Plan::M4aTranscode)
            .map(|(t, p)| (t.index as usize, *p, track_path(&dir, t.position, *p)))
            .collect();
        let mut transcode: Vec<(usize, PathBuf)> = todo
            .iter()
            .filter(|(_, p)| *p == Plan::M4aTranscode)
            .map(|(t, p)| (t.position, track_path(&dir, t.position, *p)))
            .collect();
        if extract_native(path, &native).is_err() {
            // Rare container quirks (odd Opus headers, say): fall back to a transcode.
            for (t, _) in todo.iter().filter(|(_, p)| *p != Plan::M4aTranscode) {
                let target = track_path(&dir, t.position, Plan::M4aTranscode);
                let _ = std::fs::remove_file(track_path(&dir, t.position, Plan::Webm));
                transcode.push((t.position, target));
            }
            for (_, _, target) in &native {
                let _ = std::fs::remove_file(target);
            }
        }
        extract_ffmpeg(path, &transcode)?;
    }

    let mut files = Vec::with_capacity(plans.len());
    for (t, plan) in &plans {
        // A native track that fell back to a transcode lives under the `.m4a` name.
        let file = [*plan, Plan::M4aTranscode]
            .into_iter()
            .map(|p| track_path(&dir, t.position, p))
            .find(|f| ready(f))
            .ok_or_else(|| format!("Audio track {} could not be extracted.", t.position + 1))?;
        files.push(TrackFile {
            position: t.position,
            index: t.index,
            title: t.title.clone(),
            file,
        });
    }
    touch(&files.iter().map(|f| f.file.clone()).collect::<Vec<_>>());
    enforce_cap(cache_root, &dir, CACHE_CAP_BYTES);
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_decides_how_a_track_is_extracted() {
        assert_eq!(Plan::for_codec("opus"), Plan::Webm);
        assert_eq!(Plan::for_codec("aac"), Plan::M4aCopy);
        assert_eq!(Plan::for_codec("ac3"), Plan::M4aTranscode);
        assert_eq!(Plan::Webm.ext(), "webm");
        assert_eq!(Plan::M4aTranscode.ext(), "m4a");
    }

    #[test]
    fn cache_key_changes_with_the_file() {
        let dir = std::env::temp_dir().join(format!("suicap-audiox-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        std::fs::write(&f, b"one").unwrap();
        let k1 = cache_key(&f);
        assert_eq!(k1, cache_key(&f));
        std::fs::write(&f, b"longer content").unwrap();
        assert_ne!(k1, cache_key(&f));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prune_removes_only_old_folders_other_than_the_one_in_use() {
        let root = std::env::temp_dir().join(format!("suicap-audiox-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |name: &str, age_days: u64| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            let f = d.join("track-0.m4a");
            std::fs::write(&f, b"x").unwrap();
            let t = SystemTime::now() - Duration::from_secs(age_days * 86_400);
            std::fs::OpenOptions::new()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(t)
                .unwrap();
            d
        };
        let old = mk("old", 5);
        let fresh = mk("fresh", 0);
        let keep = mk("keep", 5);
        prune(&root, &keep);
        assert!(!old.exists(), "unused for five days");
        assert!(keep.exists(), "the folder in use is never pruned");
        assert!(fresh.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_cache_cap_removes_the_oldest_folders_and_spares_the_current_one() {
        let root = std::env::temp_dir().join(format!("suicap-audiox-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |name: &str, age_days: u64| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            let f = d.join("t.m4a");
            std::fs::write(&f, vec![0u8; 1000]).unwrap();
            let t = SystemTime::now() - Duration::from_secs(age_days * 86_400);
            std::fs::OpenOptions::new()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(t)
                .unwrap();
            d
        };
        let (oldest, middle, newest, current) = (mk("a", 3), mk("b", 2), mk("c", 1), mk("cur", 9));
        enforce_cap(&root, &current, 2500);
        assert!(!oldest.exists() && !middle.exists(), "oldest folders go first");
        assert!(newest.exists() && current.exists());
        enforce_cap(&root, &current, 0);
        assert!(
            !newest.exists() && current.exists(),
            "the current folder is never removed"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error_and_leaves_no_cache_behind() {
        let root = std::env::temp_dir().join(format!("suicap-audiox-miss-{}", std::process::id()));
        assert!(prepare(Path::new("Z:/nope.mkv"), &root).is_err());
        assert!(!root.exists());
    }

    /// Needs the vendored ffmpeg with its DLLs on PATH:
    /// `cargo test -p suicap-core audio_x -- --ignored`.
    #[test]
    #[ignore]
    fn extracts_playable_files_for_every_codec() {
        let dir = std::env::temp_dir().join(format!("suicap-audiox-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("multi.mkv");
        // Position 0 Opus, 1 AAC, 2 AC-3 (transcoded).
        let ok = tools::command()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=30:duration=3",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=3"])
            .args(["-f", "lavfi", "-i", "sine=frequency=660:duration=3"])
            .args(["-f", "lavfi", "-i", "sine=frequency=880:duration=3"])
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-map",
                "3:a",
                "-c:v",
                "libopenh264",
            ])
            .args(["-c:a:0", "libopus", "-c:a:1", "aac", "-c:a:2", "ac3"])
            .args([
                "-metadata:s:a:0",
                "title=Game",
                "-metadata:s:a:1",
                "title=Mic",
                "-metadata:s:a:2",
                "title=Chat",
            ])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cache = dir.join("editor-cache");
        let t = std::time::Instant::now();
        let files = prepare(&src, &cache).unwrap();
        eprintln!("first extraction {:?}", t.elapsed());
        assert_eq!(files.len(), 3);
        let titles: Vec<_> = files.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["Game", "Mic", "Chat"]);
        let exts: Vec<_> = files
            .iter()
            .map(|f| f.file.extension().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(exts, ["webm", "m4a", "m4a"]);
        for f in &files {
            let len = std::fs::metadata(&f.file).unwrap().len();
            // Audio-only files have no video, which probe() rejects, so read them natively.
            let ctx = super::super::open(&f.file).unwrap();
            // SAFETY: read-only access to an open, probed input guarded by `ctx`.
            let (n, codec, dur) = unsafe {
                let fmt = &*ctx.0;
                let st = &**fmt.streams;
                (
                    fmt.nb_streams,
                    CStr::from_ptr(ffi::avcodec_get_name((*st.codecpar).codec_id))
                        .to_string_lossy()
                        .into_owned(),
                    fmt.duration as f64 / 1e6,
                )
            };
            eprintln!("{} {len} bytes, {n} stream, {codec}, {dur:.2}s", f.file.display());
            assert_eq!(n, 1);
            assert!((dur - 3.0).abs() < 0.3, "duration {dur}");
        }
        // A second call is served from the cache.
        let t = std::time::Instant::now();
        let again = prepare(&src, &cache).unwrap();
        eprintln!("cached {:?}", t.elapsed());
        assert_eq!(again, files);
        assert!(!partial(&files[0].file).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
