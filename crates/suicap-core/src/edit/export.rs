//! Runs an export request end to end: reserves the output name, picks the native lossless
//! join or the `ffmpeg.exe` re-encode, and leaves no `.tmp` or placeholder behind on
//! failure or cancel. No Tauri here; the app shell supplies the allowlist check and events.

use std::path::{Path, PathBuf};

use super::ffmpeg::{
    args::{self, ExactJob, Level, PieceInput},
    encoders,
    runner::{self, Control, Progress, RunError},
};
use super::{
    compat, lossless,
    model::{AudioMode, ExportRequest, Mode, Plan, audio_slots, target_size},
};
use crate::{clips, mux};

#[derive(Debug, PartialEq, Eq)]
pub enum ExportError {
    Cancelled,
    Failed(String),
}

impl From<String> for ExportError {
    fn from(s: String) -> Self {
        ExportError::Failed(s)
    }
}

/// Why a lossless export is not possible for this plan, or `None` when it is.
pub fn lossless_blocker(plan: &Plan) -> Result<Option<String>, String> {
    if plan.req.audio == AudioMode::Mixdown {
        return Ok(Some("Mixing the tracks into one needs the exact export.".into()));
    }
    let slots = audio_slots(&plan.pieces, &plan.req.tracks);
    if slots.iter().any(|s| s.volume != 100) {
        return Ok(Some("Changing a track's volume needs the exact export.".into()));
    }
    // A muted track is left out whole; edits to parts of a track that is kept need a re-encode.
    if plan
        .pieces
        .iter()
        .any(|p| p.levels.iter().any(|l| slots.iter().any(|s| s.position == l.position)))
    {
        return Ok(Some(
            "Muted, deleted or re-levelled audio clips need the exact export.".into(),
        ));
    }
    let paths: Vec<PathBuf> = plan.pieces.iter().map(|p| p.path.clone()).collect();
    Ok(compat::check(&paths)?.reason)
}

/// Audio tracks an exact export of `plan` writes.
pub fn audio_track_count(plan: &Plan) -> usize {
    let slots = audio_slots(&plan.pieces, &plan.req.tracks).len();
    match (slots, plan.req.audio) {
        (0, _) => 0,
        (_, AudioMode::Mixdown) => 1,
        (n, AudioMode::Separate) => n,
    }
}

/// Share of a size limit the video may use: rate control lands within a few percent, and the
/// container and audio add a little on top.
const TARGET_SAFETY: f64 = 0.9;
/// Below this a picture is not worth keeping; a very long clip then goes over its limit.
const TARGET_MIN_KBPS: f64 = 150.0;
const TARGET_MAX_KBPS: f64 = 80_000.0;
/// Fewest bits per pixel per frame (H.264) a target export accepts before it shrinks the frame.
const TARGET_MIN_BPP: f64 = 0.05;
const SHRINK_HEIGHTS: [u32; 4] = [1080, 720, 480, 360];

/// Frame size and video bitrate (kbps) an exact export of `plan` uses.
///
/// With a size limit the bitrate comes from the limit and the length, and, unless a frame size
/// was chosen, the frame shrinks (never grows) until the picture has enough bits per pixel.
pub fn exact_fit(plan: &Plan) -> ((u32, u32), u32) {
    let req = &plan.req;
    let first = &plan.pieces[0].info;
    let Some(mb) = req.target_mb else {
        let size = target_size(req.size, first);
        return (size, args::bitrate_kbps(req.quality, req.codec, size, first.fps));
    };
    let budget_kbits = f64::from(mb) * 1024.0 * 1024.0 * 8.0 / 1000.0 * TARGET_SAFETY;
    let audio = f64::from(args::AUDIO_KBPS) * audio_track_count(plan) as f64;
    let kbps = (budget_kbits / plan.total_s.max(0.1) - audio).clamp(TARGET_MIN_KBPS, TARGET_MAX_KBPS);
    (fit_size(plan, kbps), kbps.round() as u32)
}

fn fit_size(plan: &Plan, kbps: f64) -> (u32, u32) {
    let req = &plan.req;
    let first = &plan.pieces[0].info;
    let original = target_size(super::model::Resolution::Original, first);
    if req.size != super::model::Resolution::Original {
        return target_size(req.size, first);
    }
    let efficiency = match req.codec {
        super::model::Codec::H264 => 1.0,
        super::model::Codec::Hevc => 0.75,
        super::model::Codec::Av1 => 0.65,
    };
    let enough = |(w, h): (u32, u32)| {
        kbps * 1000.0 / (f64::from(w) * f64::from(h) * first.fps.max(1.0)) >= TARGET_MIN_BPP * efficiency
    };
    if enough(original) {
        return original;
    }
    let even = |v: f64| ((v / 2.0).floor() as u32 * 2).max(2);
    let mut size = original;
    for h in SHRINK_HEIGHTS.into_iter().filter(|h| *h < original.1) {
        let w = even(f64::from(original.0) * f64::from(h) / f64::from(original.1));
        size = (w, h);
        if enough(size) {
            break;
        }
    }
    size
}

/// The video bitrate an exact export of `plan` would use.
pub fn exact_bitrate_kbps(plan: &Plan) -> u32 {
    exact_fit(plan).1
}

/// Free bytes on the volume holding `dir`, for the current user.
pub fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call, and `free`
    // is a valid out pointer; the other two out parameters are optional.
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            windows::core::PCWSTR(wide.as_ptr()),
            Some(&mut free),
            None,
            None,
        )
    }
    .ok()
    .map(|()| free)
}

/// "C:" for drive paths (also behind the `\?\` prefix); the whole folder otherwise.
fn drive_label(path: &Path) -> String {
    let plain = clips::shell_path(path);
    let text = plain.to_string_lossy();
    match text.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:", *d as char),
        _ => text.into_owned(),
    }
}

/// Fails when the output volume has less than the estimate plus 10% free.
pub fn ensure_space(plan: &Plan, dir: &Path) -> Result<(), String> {
    let need = (super::estimate::estimate_bytes(plan) as f64 * 1.1) as u64;
    match free_bytes(dir) {
        Some(free) if free < need => Err(format!(
            "Not enough free space on {} (needs about {:.1} GB).",
            drive_label(dir),
            need as f64 / (1u64 << 30) as f64
        )),
        _ => Ok(()),
    }
}

/// The placeholder file reserved for the output; removed unless the export succeeded.
struct Placeholder {
    path: PathBuf,
    keep: bool,
}

impl Drop for Placeholder {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn plain(p: &Path) -> String {
    clips::shell_path(p).to_string_lossy().into_owned()
}

fn exact_job(plan: &Plan, output: &Path) -> Result<ExactJob, String> {
    let req = &plan.req;
    let first = &plan.pieces[0].info;
    let (size, bitrate_kbps) = exact_fit(plan);
    if super::tools::ffmpeg_path().is_none() {
        return Err("ffmpeg.exe was not found next to the app, so only the fast export works.".into());
    }
    let encoder = encoders::best(req.codec)
        .ok_or_else(|| format!("No {} encoder works on this computer.", req.codec.name().to_uppercase()))?;
    Ok(ExactJob {
        pieces: plan
            .pieces
            .iter()
            .map(|p| PieceInput {
                path: plain(&p.path),
                start_s: p.start_s,
                dur_s: p.dur_s,
                audio_streams: p.info.audio.len(),
                levels: p
                    .levels
                    .iter()
                    .map(|l| Level {
                        position: l.position,
                        // Times count from the piece's first frame: `-ss` starts it at zero.
                        from_s: (l.start_frame - p.start_frame) as f64 / p.info.fps,
                        to_s: (l.end_frame - p.start_frame) as f64 / p.info.fps,
                        volume: l.volume,
                    })
                    .collect(),
            })
            .collect(),
        slots: audio_slots(&plan.pieces, &req.tracks),
        mixdown: req.audio == AudioMode::Mixdown,
        size,
        fps: (first.fps_num, first.fps_den),
        codec: req.codec,
        encoder: encoder.encoder.clone(),
        bitrate_kbps,
        strict_rate: req.target_mb.is_some(),
        container: req.container,
        output: output.to_string_lossy().into_owned(),
    })
}

/// Runs the export described by `plan`; returns the finished file, named `<stem>_edit.<ext>`
/// and placed in `req.out_dir`, or else in the folder of the first piece's source.
pub fn run(plan: &Plan, ctl: &Control, progress: &dyn Fn(Progress)) -> Result<PathBuf, ExportError> {
    let req: &ExportRequest = &plan.req;
    if ctl.is_cancelled() {
        return Err(ExportError::Cancelled);
    }
    if req.mode == Mode::Lossless
        && let Some(reason) = lossless_blocker(plan)?
    {
        return Err(ExportError::Failed(reason));
    }
    let source = &plan.pieces[0].path;
    let dir = match &req.out_dir {
        Some(d) if d.is_dir() => Some(d.as_path()),
        Some(_) => {
            return Err(ExportError::Failed(
                "The export folder is gone. Choose another one.".into(),
            ));
        }
        None => source.parent(),
    };
    if let Some(dir) = dir {
        ensure_space(plan, dir)?;
    }
    let out = match dir {
        Some(d) => clips::reserve_edit_target_in(d, source, req.container.ext()),
        None => clips::reserve_edit_target(source, req.container.ext()),
    }
    .map_err(|e| format!("Could not create the output file: {e}"))?;
    let mut placeholder = Placeholder {
        path: out.clone(),
        keep: false,
    };
    let tmp = mux::temp_path(&out).map_err(|e| format!("Could not create the temporary file: {e}"))?;

    match req.mode {
        Mode::Lossless => {
            let cuts: Vec<(PathBuf, i64, i64)> = plan
                .pieces
                .iter()
                .map(|p| (p.path.clone(), p.start_us(), p.end_us()))
                .collect();
            let total = plan.total_s;
            lossless::join(
                &cuts,
                &req.tracks,
                &out,
                &|f| {
                    progress(Progress {
                        percent: f * 100.0,
                        time_s: f * total,
                        speed: String::new(),
                    })
                },
                ctl.flag(),
            )
            .map_err(|e| {
                if e == lossless::CANCELLED {
                    ExportError::Cancelled
                } else {
                    ExportError::Failed(e)
                }
            })?;
        }
        Mode::Exact => {
            let guard = TempFile(tmp.clone());
            let job = exact_job(plan, &tmp)?;
            runner::run(args::build_args(&job), job.total_s(), ctl, progress).map_err(|e| match e {
                RunError::Cancelled => ExportError::Cancelled,
                RunError::Failed(m) => ExportError::Failed(m),
            })?;
            if ctl.is_cancelled() {
                return Err(ExportError::Cancelled);
            }
            mux::replace_file(&tmp, &out).map_err(|e| format!("Could not save the file: {e}"))?;
            drop(guard);
        }
    }
    if ctl.is_cancelled() {
        return Err(ExportError::Cancelled);
    }
    placeholder.keep = true;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{
        model::{Codec, Container, PieceSpec, Quality, Resolution, TrackEdit, plan},
        probe,
        testutil::make_clip,
        tools,
    };
    use super::*;
    use std::sync::atomic::Ordering;

    fn request(pieces: Vec<PieceSpec>, mode: Mode) -> ExportRequest {
        ExportRequest {
            pieces,
            mode,
            container: Container::Mp4,
            codec: Codec::H264,
            size: Resolution::Original,
            quality: Quality::Small,
            audio: AudioMode::Separate,
            tracks: vec![],
            out_dir: None,
            target_mb: None,
        }
    }

    fn spec(path: &Path, start: u64, end: u64) -> PieceSpec {
        PieceSpec {
            path: path.to_string_lossy().into_owned(),
            start_frame: start,
            end_frame: end,
            audio: vec![],
        }
    }

    fn allow_all(p: &str) -> Result<PathBuf, String> {
        Ok(PathBuf::from(p))
    }

    fn make_media(dir: &Path, name: &str, size: &str, rate: u32, extra_audio: bool) -> PathBuf {
        let out = dir.join(name);
        let mut cmd = tools::command().unwrap();
        cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc2=size={size}:rate={rate}:duration=4"))
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4"]);
        if extra_audio {
            cmd.args(["-f", "lavfi", "-i", "sine=frequency=880:duration=4"]);
        }
        cmd.args(["-map", "0:v", "-map", "1:a"]);
        if extra_audio {
            cmd.args(["-map", "2:a"]);
        }
        cmd.args([
            "-c:v",
            "libopenh264",
            "-g",
            &rate.to_string(),
            "-b:v",
            "400k",
            "-c:a",
            "aac",
        ]);
        cmd.args(["-metadata:s:a:0", "title=Game", "-metadata:s:a:0", "handler_name=Game"]);
        if extra_audio {
            cmd.args(["-metadata:s:a:1", "title=Mic", "-metadata:s:a:1", "handler_name=Mic"]);
        }
        assert!(cmd.arg(&out).status().unwrap().success());
        out
    }

    #[test]
    fn free_space_is_read_and_a_huge_need_is_refused() {
        let dir = std::env::temp_dir();
        assert!(free_bytes(&dir).unwrap() > 0);
        let info = super::super::model::testutil::info(7680, 4320, (120, 1), &[]);
        let mut p = Plan {
            req: request(vec![], Mode::Exact),
            pieces: vec![super::super::model::testutil::piece("a.mp4", 0, 120, info)],
            total_s: 24.0 * 3600.0 * 100.0,
        };
        let e = ensure_space(&p, &dir).unwrap_err();
        assert!(e.starts_with("Not enough free space on "), "{e}");
        assert!(e.ends_with("GB)."), "{e}");
        p.total_s = 1.0;
        assert!(ensure_space(&p, &dir).is_ok());
        assert_eq!(drive_label(Path::new("\\\\?\\C:\\x\\y")), "C:");
    }

    #[test]
    fn lossless_refuses_what_it_cannot_do() {
        // Mixdown and volume are decided before any file is probed, so no media is needed.
        let mut req = request(vec![], Mode::Lossless);
        req.audio = AudioMode::Mixdown;
        let p = Plan {
            req,
            pieces: vec![],
            total_s: 0.0,
        };
        assert!(lossless_blocker(&p).unwrap().unwrap().contains("exact"));
        let mut req = request(vec![], Mode::Lossless);
        req.tracks = vec![TrackEdit {
            position: 0,
            mute: false,
            volume: 150,
        }];
        let info = super::super::model::testutil::info(320, 240, (30, 1), &[("aac", "A")]);
        let p = Plan {
            req,
            pieces: vec![super::super::model::testutil::piece("a.mp4", 0, 30, info)],
            total_s: 1.0,
        };
        assert!(lossless_blocker(&p).unwrap().unwrap().contains("volume"));
        let info = super::super::model::testutil::info(320, 240, (30, 1), &[("aac", "A")]);
        let mut edited = super::super::model::testutil::piece("a.mp4", 0, 30, info);
        edited.levels = vec![super::super::model::LevelSpec {
            position: 0,
            start_frame: 5,
            end_frame: 10,
            volume: 0,
        }];
        let p = Plan {
            req: request(vec![], Mode::Lossless),
            pieces: vec![edited],
            total_s: 1.0,
        };
        assert!(lossless_blocker(&p).unwrap().unwrap().contains("clips"));
    }

    /// Needs the vendored ffmpeg with its DLLs on PATH:
    /// `cargo test -p suicap-core export -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn exact_export_joins_mixed_sources_with_separate_tracks() {
        let dir = std::env::temp_dir().join(format!("suicap-export-exact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = make_media(&dir, "a_2026-01-01_00-00-00.mkv", "640x360", 30, true);
        let b = make_media(&dir, "b_2026-01-01_00-00-01.mp4", "320x240", 25, false);
        let req = request(vec![spec(&a, 0, 60), spec(&b, 25, 75), spec(&a, 60, 90)], Mode::Exact);
        let plan = plan(&req, &allow_all).unwrap();
        let t = std::time::Instant::now();
        let last = std::cell::Cell::new(0.0);
        let out = run(&plan, &Control::default(), &|p| last.set(p.percent)).unwrap();
        eprintln!("exact export took {:?}, last progress {}", t.elapsed(), last.get());
        let m = probe::probe(&out).unwrap();
        eprintln!("{m:?}");
        assert_eq!((m.width, m.height), (640, 360), "first piece sets the frame");
        assert!((m.fps - 30.0).abs() < 0.1, "fps {}", m.fps);
        assert!((m.duration - 5.0).abs() < 0.4, "duration {}", m.duration);
        assert_eq!(m.audio.len(), 2, "both tracks kept, silence where B has none");
        assert_eq!(m.audio[0].title, "Game");
        assert_eq!(m.audio[1].title, "Mic");
        assert!(out.file_name().unwrap().to_string_lossy().ends_with("_edit.mp4"));
        assert!(last.get() > 90.0);
        let mut tmp = out.as_os_str().to_owned();
        tmp.push(".tmp");
        assert!(!PathBuf::from(tmp).exists());

        // Mixdown: one audio track, titled Mix; MKV container with Opus.
        let mut mix = request(vec![spec(&a, 0, 60), spec(&b, 25, 75)], Mode::Exact);
        mix.audio = AudioMode::Mixdown;
        mix.container = Container::Mkv;
        let mixed = run(&plan_of(&mix), &Control::default(), &|_| {}).unwrap();
        let mm = probe::probe(&mixed).unwrap();
        assert_eq!(mm.audio.len(), 1, "mixdown gives one track");
        assert_eq!(mm.audio[0].codec, "opus");
        assert_eq!(mm.audio[0].title, "Mix");
        assert!((mm.duration - 4.0).abs() < 0.4, "duration {}", mm.duration);

        // Muting and volume: Mic muted leaves one track; volume works.
        let mut muted = request(vec![spec(&a, 0, 60)], Mode::Exact);
        muted.tracks = vec![
            TrackEdit {
                position: 1,
                mute: true,
                volume: 100,
            },
            TrackEdit {
                position: 0,
                mute: false,
                volume: 50,
            },
        ];
        let mt = run(&plan_of(&muted), &Control::default(), &|_| {}).unwrap();
        let mi = probe::probe(&mt).unwrap();
        assert_eq!(mi.audio.len(), 1);
        assert_eq!(mi.audio[0].title, "Game");

        // Cut, muted and re-levelled clips, enough of them to need several filters.
        let mut clips = spec(&a, 30, 120);
        clips.audio = (0..40u64)
            .map(|i| super::super::model::LevelSpec {
                position: 0,
                start_frame: 30 + i * 2,
                end_frame: 31 + i * 2,
                volume: 0,
            })
            .collect();
        // The Mic is deleted for the whole piece and half volume for nothing else.
        clips.audio.push(super::super::model::LevelSpec {
            position: 1,
            start_frame: 0,
            end_frame: 900,
            volume: 0,
        });
        let cut = run(
            &plan_of(&request(vec![clips], Mode::Exact)),
            &Control::default(),
            &|_| {},
        )
        .unwrap();
        assert_eq!(probe::probe(&cut).unwrap().audio.len(), 2);
        let mean = |track: usize| {
            let out = tools::command()
                .unwrap()
                .args(["-hide_banner", "-nostats", "-i"])
                .arg(&cut)
                .args([
                    "-map",
                    &format!("0:a:{track}"),
                    "-af",
                    "volumedetect",
                    "-f",
                    "null",
                    "-",
                ])
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stderr).into_owned();
            let tail = text.split("mean_volume: ").nth(1).expect("volumedetect output");
            tail.split(" dB").next().unwrap().parse::<f64>().unwrap()
        };
        eprintln!("clip-edited levels: game {} dB, mic {} dB", mean(0), mean(1));
        assert!(mean(0) > -40.0, "the Game track is still heard between the cuts");
        assert!(mean(1) < -70.0, "the deleted Mic clip is silent");

        // Cancel before start leaves no files.
        let stop = Control::default();
        stop.cancel();
        let before = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(
            run(&plan_of(&muted), &stop, &|_| {}).unwrap_err(),
            ExportError::Cancelled
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
        // A cancel mid-way kills ffmpeg and cleans up.
        let ctl = std::sync::Arc::new(Control::default());
        let killer = ctl.clone();
        let long = request(vec![spec(&a, 0, 120); 40], Mode::Exact);
        let lp = plan_of(&long);
        let h = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(700));
            killer.cancel();
        });
        let before = std::fs::read_dir(&dir).unwrap().count();
        let res = run(&lp, &ctl, &|_| {});
        h.join().unwrap();
        assert_eq!(res.unwrap_err(), ExportError::Cancelled);
        assert!(ctl.flag().load(Ordering::SeqCst));
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            before,
            "no .tmp or placeholder left"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn plan_of(req: &ExportRequest) -> Plan {
        plan(req, &allow_all).unwrap()
    }

    fn limited(mb: Option<u32>, w: u32, h: u32, secs: f64, size: Resolution) -> Plan {
        let info = super::super::model::testutil::info(w, h, (60, 1), &[("aac", "A")]);
        let mut req = request(vec![], Mode::Exact);
        req.target_mb = mb;
        req.size = size;
        req.audio = AudioMode::Mixdown;
        Plan {
            req,
            pieces: vec![super::super::model::testutil::piece("a.mp4", 0, 60, info)],
            total_s: secs,
        }
    }

    #[test]
    fn a_size_limit_sets_the_bitrate_from_the_length() {
        // 10 MiB, 90% for the video: 75 497 kbit over 30 s, minus 128 kbps of audio.
        let (size, kbps) = exact_fit(&limited(Some(10), 1920, 1080, 30.0, Resolution::Original));
        assert_eq!(kbps, 2389);
        // 2388 kbps is 0.019 bits per pixel at 60 fps: the frame shrinks until it is enough.
        assert_eq!(size, (852, 480));
        // Quality alone keeps the old behaviour.
        let plain = limited(None, 1920, 1080, 30.0, Resolution::Original);
        let fps = plain.pieces[0].info.fps;
        assert_eq!(
            exact_fit(&plain),
            (
                (1920, 1080),
                args::bitrate_kbps(plain.req.quality, Codec::H264, (1920, 1080), fps)
            )
        );
    }

    #[test]
    fn a_size_limit_never_enlarges_and_respects_a_chosen_size() {
        let (size, _) = exact_fit(&limited(Some(100), 640, 360, 10.0, Resolution::Original));
        assert_eq!(size, (640, 360), "plenty of bits: keep the source size");
        let (size, _) = exact_fit(&limited(Some(1), 1280, 720, 600.0, Resolution::Original));
        assert_eq!(size, (640, 360), "starved: smallest step, not below");
        let (size, _) = exact_fit(&limited(Some(1), 1920, 1080, 600.0, Resolution::P720));
        assert_eq!(size, (1280, 720), "a chosen size is kept");
    }

    #[test]
    fn a_very_long_clip_floors_the_bitrate_instead_of_going_negative() {
        let (_, kbps) = exact_fit(&limited(Some(1), 1920, 1080, 36_000.0, Resolution::Original));
        assert_eq!(kbps, 150);
    }

    #[test]
    #[ignore]
    fn lossless_export_end_to_end_and_incompatible_sources_are_refused() {
        let dir = std::env::temp_dir().join(format!("suicap-export-lossless-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = make_clip("lossless-export", "mp4");
        let other = make_media(&dir, "o_2026-01-01_00-00-00.mp4", "640x360", 30, true);
        let ok = request(vec![spec(&a, 0, 60), spec(&a, 60, 100)], Mode::Lossless);
        let out = run(&plan_of(&ok), &Control::default(), &|_| {}).unwrap();
        let m = probe::probe(&out).unwrap();
        assert_eq!(m.audio.len(), 2);
        assert!(out.file_name().unwrap().to_string_lossy().ends_with("_edit.mp4"));
        let bad = request(vec![spec(&a, 0, 60), spec(&other, 0, 60)], Mode::Lossless);
        let e = run(&plan_of(&bad), &Control::default(), &|_| {}).unwrap_err();
        let ExportError::Failed(reason) = e else {
            panic!("expected a failure")
        };
        assert!(reason.starts_with("Clip 2 is 640"), "{reason}");
        std::fs::remove_dir_all(a.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
