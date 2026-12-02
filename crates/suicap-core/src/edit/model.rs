//! Export request types (the editor contract) and their validation against freshly probed
//! media. The UI sends frames and track choices; everything about the media (fps, size,
//! stream layout) is read again here and never taken from the request.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::probe::{self, MediaInfo};

pub const MAX_PIECES: usize = 200;
pub const MAX_TOTAL_SECS: f64 = 24.0 * 3600.0;
/// Re-levelled audio ranges one piece may carry, over all its tracks.
pub const MAX_LEVELS: usize = 2000;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PieceSpec {
    pub path: String,
    pub start_frame: u64,
    pub end_frame: u64,
    /// Parts of this piece's audio tracks that do not play at 100%.
    #[serde(default)]
    pub audio: Vec<LevelSpec>,
}

/// `volume` percent for source frames `[start_frame, end_frame)` of one audio position:
/// a muted or deleted clip is volume 0. It multiplies the track's own volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct LevelSpec {
    pub position: usize,
    pub start_frame: u64,
    pub end_frame: u64,
    pub volume: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TrackEdit {
    /// 0-based audio position.
    pub position: usize,
    pub mute: bool,
    /// Percent, 0..=200.
    pub volume: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(tag = "kind")]
pub enum Resolution {
    #[default]
    #[serde(rename = "original")]
    Original,
    #[serde(rename = "p1080")]
    P1080,
    #[serde(rename = "p720")]
    P720,
    #[serde(rename = "p480")]
    P480,
    #[serde(rename = "custom")]
    Custom { width: u32, height: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Lossless,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Mp4,
    Mkv,
}

impl Container {
    pub fn ext(self) -> &'static str {
        match self {
            Container::Mp4 => "mp4",
            Container::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
            Codec::Av1 => "av1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    High,
    #[default]
    Standard,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    #[default]
    Separate,
    Mixdown,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExportRequest {
    pub pieces: Vec<PieceSpec>,
    pub mode: Mode,
    pub container: Container,
    #[serde(default)]
    pub codec: Codec,
    #[serde(default)]
    pub size: Resolution,
    #[serde(default)]
    pub quality: Quality,
    #[serde(default)]
    pub audio: AudioMode,
    #[serde(default)]
    pub tracks: Vec<TrackEdit>,
    /// Folder for the finished file; `None` puts it beside the first piece's source.
    #[serde(default)]
    pub out_dir: Option<PathBuf>,
    /// Fit the file under this many MiB: the exact export then picks the bitrate (and, unless a
    /// size was chosen, the frame size) from the length instead of from `quality`.
    #[serde(default)]
    pub target_mb: Option<u32>,
}

/// Largest size limit a request may ask for, in MiB.
pub const MAX_TARGET_MB: u32 = 10_000;

/// A piece after its source was probed again and its frames clamped.
#[derive(Debug, Clone)]
pub struct ResolvedPiece {
    pub path: PathBuf,
    pub info: MediaInfo,
    pub start_frame: u64,
    pub end_frame: u64,
    /// Seconds into the source, and length.
    pub start_s: f64,
    pub dur_s: f64,
    /// Audio ranges clamped to the piece; they never reach outside `[start_frame, end_frame)`.
    pub levels: Vec<LevelSpec>,
}

impl ResolvedPiece {
    /// Start for a lossless cut, half a frame late so a keyframe exactly on the In frame
    /// still counts as "at or before".
    pub fn start_us(&self) -> i64 {
        ((self.start_frame as f64 + 0.5) / self.info.fps * 1e6) as i64
    }

    /// Last timestamp a lossless cut keeps, half a frame before the (exclusive) Out frame.
    pub fn end_us(&self) -> i64 {
        ((self.end_frame as f64 - 0.5) / self.info.fps * 1e6) as i64
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub req: ExportRequest,
    pub pieces: Vec<ResolvedPiece>,
    pub total_s: f64,
}

/// An audio position that reaches the output.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub position: usize,
    /// Percent.
    pub volume: u32,
    pub title: String,
}

/// Audio positions that are not muted and exist in at least one piece.
pub fn audio_slots(pieces: &[ResolvedPiece], tracks: &[TrackEdit]) -> Vec<Slot> {
    let most = pieces.iter().map(|p| p.info.audio.len()).max().unwrap_or(0);
    (0..most)
        .filter_map(|position| {
            let edit = tracks.iter().find(|t| t.position == position);
            if edit.is_some_and(|t| t.mute) {
                return None;
            }
            let title = pieces
                .iter()
                .find_map(|p| p.info.audio.get(position))
                .map(|a| a.title.clone())
                .unwrap_or_default();
            Some(Slot {
                position,
                volume: edit.map_or(100, |t| t.volume),
                title,
            })
        })
        .collect()
}

fn even(v: u32) -> u32 {
    (v / 2 * 2).max(2)
}

/// Output frame size for the request: a preset, a custom size, or the first piece's.
pub fn target_size(size: Resolution, first: &MediaInfo) -> (u32, u32) {
    match size {
        Resolution::Original => (even(first.width), even(first.height)),
        Resolution::P1080 => (1920, 1080),
        Resolution::P720 => (1280, 720),
        Resolution::P480 => (854, 480),
        Resolution::Custom { width, height } => (even(width.clamp(16, 8192)), even(height.clamp(16, 8192))),
    }
}

/// Probes every distinct source once and clamps each piece to its file. `check` turns the
/// path the UI sent into a path the editor allows (the allowlist).
pub fn plan(req: &ExportRequest, check: &dyn Fn(&str) -> Result<PathBuf, String>) -> Result<Plan, String> {
    if req.pieces.is_empty() {
        return Err("Add at least one piece to export.".into());
    }
    if req.pieces.len() > MAX_PIECES {
        return Err(format!("An export can have at most {MAX_PIECES} pieces."));
    }
    if req.tracks.iter().any(|t| t.volume > 200) {
        return Err("Track volume must be between 0 and 200.".into());
    }
    if req.target_mb.is_some_and(|mb| mb == 0 || mb > MAX_TARGET_MB) {
        return Err(format!("The size limit must be between 1 and {MAX_TARGET_MB} MB."));
    }
    let mut cache: HashMap<PathBuf, MediaInfo> = HashMap::new();
    let mut pieces = Vec::with_capacity(req.pieces.len());
    for (i, spec) in req.pieces.iter().enumerate() {
        let n = i + 1;
        let path = check(&spec.path)?;
        let info = match cache.get(&path) {
            Some(info) => info.clone(),
            None => {
                let info = probe::probe(&path).map_err(|e| format!("Piece {n}: {e}"))?;
                cache.insert(path.clone(), info.clone());
                info
            }
        };
        if !(info.fps.is_finite() && info.fps > 0.0) {
            return Err(format!("Piece {n} has no valid frame rate."));
        }
        let end = if info.total_frames > 0 {
            spec.end_frame.min(info.total_frames)
        } else {
            spec.end_frame
        };
        if end <= spec.start_frame {
            return Err(format!("Piece {n}: Out must be after In."));
        }
        if spec.audio.len() > MAX_LEVELS {
            return Err(format!("Piece {n} has too many audio clips (at most {MAX_LEVELS})."));
        }
        if spec.audio.iter().any(|l| l.volume > 200) {
            return Err("Track volume must be between 0 and 200.".into());
        }
        let levels = spec
            .audio
            .iter()
            .map(|l| LevelSpec {
                start_frame: l.start_frame.max(spec.start_frame),
                end_frame: l.end_frame.min(end),
                ..*l
            })
            .filter(|l| l.volume != 100 && l.end_frame > l.start_frame)
            .collect();
        pieces.push(ResolvedPiece {
            path,
            start_frame: spec.start_frame,
            end_frame: end,
            start_s: spec.start_frame as f64 / info.fps,
            dur_s: (end - spec.start_frame) as f64 / info.fps,
            info,
            levels,
        });
    }
    let total_s: f64 = pieces.iter().map(|p| p.dur_s).sum();
    if total_s > MAX_TOTAL_SECS {
        return Err("The export is longer than 24 hours.".into());
    }
    Ok(Plan {
        req: req.clone(),
        pieces,
        total_s,
    })
}

/// Output file label used in messages.
pub fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod testutil {
    use super::*;
    use crate::edit::probe::AudioTrack;

    pub fn info(w: u32, h: u32, fps: (i32, i32), audio: &[(&str, &str)]) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from("x.mp4"),
            container: "mp4".into(),
            duration: 10.0,
            fps: fps.0 as f64 / fps.1 as f64,
            fps_num: fps.0,
            fps_den: fps.1,
            total_frames: (10.0 * fps.0 as f64 / fps.1 as f64) as u64,
            width: w,
            height: h,
            video_codec: "h264".into(),
            audio: audio
                .iter()
                .enumerate()
                .map(|(i, (codec, title))| AudioTrack {
                    index: i as u32 + 1,
                    position: i,
                    codec: (*codec).into(),
                    title: (*title).into(),
                    channels: 2,
                    sample_rate: 48000,
                })
                .collect(),
        }
    }

    pub fn piece(path: &str, start: u64, end: u64, info: MediaInfo) -> ResolvedPiece {
        ResolvedPiece {
            path: PathBuf::from(path),
            start_frame: start,
            end_frame: end,
            start_s: start as f64 / info.fps,
            dur_s: (end - start) as f64 / info.fps,
            info,
            levels: vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;

    #[test]
    fn request_json_matches_the_contract() {
        let req: ExportRequest = serde_json::from_str(
            r#"{"pieces":[{"path":"a.mkv","start_frame":0,"end_frame":60}],"mode":"exact","container":"mp4",
                "codec":"hevc","size":{"kind":"custom","width":640,"height":360},"quality":"small",
                "audio":"mixdown","tracks":[{"position":1,"mute":true,"volume":100}]}"#,
        )
        .unwrap();
        assert_eq!(req.mode, Mode::Exact);
        assert_eq!(req.codec, Codec::Hevc);
        assert_eq!(
            req.size,
            Resolution::Custom {
                width: 640,
                height: 360
            }
        );
        assert_eq!(req.audio, AudioMode::Mixdown);
        let r: Resolution = serde_json::from_str(r#"{"kind":"p1080"}"#).unwrap();
        assert_eq!(r, Resolution::P1080);
        let lossless: ExportRequest =
            serde_json::from_str(r#"{"pieces":[],"mode":"lossless","container":"mkv","tracks":[]}"#).unwrap();
        assert_eq!(lossless.quality, Quality::Standard);
    }

    #[test]
    fn piece_audio_ranges_are_optional_in_the_request() {
        let plain: PieceSpec = serde_json::from_str(r#"{"path":"a","start_frame":0,"end_frame":9}"#).unwrap();
        assert!(plain.audio.is_empty());
        let edited: PieceSpec = serde_json::from_str(
            r#"{"path":"a","start_frame":0,"end_frame":9,
                "audio":[{"position":1,"start_frame":2,"end_frame":5,"volume":0}]}"#,
        )
        .unwrap();
        assert_eq!(edited.audio[0].position, 1);
        assert_eq!(edited.audio[0].volume, 0);
    }

    #[test]
    fn slots_skip_muted_tracks_and_take_titles_from_the_first_piece_that_has_them() {
        let a = piece("a", 0, 30, info(1920, 1080, (30, 1), &[("aac", "Game")]));
        let b = piece(
            "b",
            0,
            30,
            info(1920, 1080, (30, 1), &[("aac", "Game2"), ("aac", "Mic")]),
        );
        let tracks = vec![TrackEdit {
            position: 0,
            mute: false,
            volume: 150,
        }];
        let slots = audio_slots(&[a.clone(), b.clone()], &tracks);
        assert_eq!(slots.len(), 2);
        assert_eq!((slots[0].volume, slots[0].title.as_str()), (150, "Game"));
        assert_eq!((slots[1].volume, slots[1].title.as_str()), (100, "Mic"));
        let muted = vec![TrackEdit {
            position: 1,
            mute: true,
            volume: 100,
        }];
        assert_eq!(audio_slots(&[a, b], &muted).len(), 1);
    }

    #[test]
    fn sizes_follow_the_preset_or_the_first_piece() {
        let i = info(1001, 563, (30, 1), &[]);
        assert_eq!(target_size(Resolution::Original, &i), (1000, 562));
        assert_eq!(target_size(Resolution::P720, &i), (1280, 720));
        assert_eq!(target_size(Resolution::Custom { width: 641, height: 3 }, &i), (640, 16));
    }

    #[test]
    fn lossless_bounds_sit_half_a_frame_inside_the_selection() {
        let p = piece("a", 30, 90, info(1920, 1080, (30, 1), &[]));
        assert_eq!(p.start_us(), 1_016_666);
        assert_eq!(p.end_us(), 2_983_333);
    }

    fn check_ok(p: &str) -> Result<PathBuf, String> {
        Ok(PathBuf::from(p))
    }

    #[test]
    fn plan_rejects_empty_and_oversized_requests() {
        let mut req = ExportRequest {
            pieces: vec![],
            mode: Mode::Exact,
            container: Container::Mp4,
            codec: Codec::H264,
            size: Resolution::Original,
            quality: Quality::Standard,
            audio: AudioMode::Separate,
            tracks: vec![],
            out_dir: None,
            target_mb: None,
        };
        assert!(plan(&req, &check_ok).is_err());
        req.pieces = vec![
            PieceSpec {
                path: "a.mp4".into(),
                start_frame: 0,
                end_frame: 1,
                audio: vec![]
            };
            MAX_PIECES + 1
        ];
        assert!(plan(&req, &check_ok).unwrap_err().contains("at most"));
        req.pieces.truncate(1);
        req.tracks = vec![TrackEdit {
            position: 0,
            mute: false,
            volume: 500,
        }];
        assert!(plan(&req, &check_ok).unwrap_err().contains("volume"));
    }

    #[test]
    fn plan_refuses_paths_the_allowlist_refuses() {
        let req = ExportRequest {
            pieces: vec![PieceSpec {
                path: "evil.mp4".into(),
                start_frame: 0,
                end_frame: 30,
                audio: vec![],
            }],
            mode: Mode::Exact,
            container: Container::Mp4,
            codec: Codec::H264,
            size: Resolution::Original,
            quality: Quality::Standard,
            audio: AudioMode::Separate,
            tracks: vec![],
            out_dir: None,
            target_mb: None,
        };
        let deny = |_: &str| Err("that file is not open in the editor".to_string());
        assert!(plan(&req, &deny).unwrap_err().contains("not open"));
    }
}
