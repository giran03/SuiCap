//! Builds the `ffmpeg.exe` argument list for an exact (re-encoding) export.
//!
//! Every piece gets its own `-ss/-t -i`, is normalised to the first piece's frame rate and
//! to one letterboxed frame size, and its audio positions are kept as separate tracks
//! (silence where a piece lacks one) or mixed into one. `concat` then joins the pieces.
//! File paths only ever appear as plain arguments, never inside the filter graph. The
//! program name and the progress options are added by the runner.

use super::super::{
    model::{Codec, Container, Quality, Slot},
    tools,
};

const AUDIO_RATE: u32 = 48_000;
/// Ranges in one `volume` filter: ffmpeg's expression parser has a depth limit.
const RANGES_PER_FILTER: usize = 32;
/// Samples per audio frame (10 ms) while ranges are applied: `enable` is judged per frame.
const LEVEL_FRAME_SAMPLES: u32 = AUDIO_RATE / 100;
const AUDIO_BITRATE: &str = "128k";
/// Audio bitrate added to an estimate per output track.
pub const AUDIO_KBPS: u32 = 128;
const MIN_KBPS: f64 = 1_000.0;
const MAX_KBPS: f64 = 80_000.0;

/// A stream inside the filter graph: a raw input pad or a labelled filter output.
pub(super) enum Stream {
    Input(String),
    Label(usize),
}

impl Stream {
    pub(super) fn pad(&self) -> String {
        match self {
            Stream::Input(name) => format!("[{name}]"),
            Stream::Label(n) => format!("[s{n}]"),
        }
    }
}

#[derive(Default)]
pub(super) struct Graph {
    pub(super) filters: Vec<String>,
}

impl Graph {
    pub(super) fn apply(&mut self, stream: Stream, filter: String) -> Stream {
        let n = self.filters.len();
        self.filters.push(format!("{}{filter}[s{n}]", stream.pad()));
        Stream::Label(n)
    }

    /// A node with no input pad, such as generated silence.
    pub(super) fn source(&mut self, filter: String) -> Stream {
        let n = self.filters.len();
        self.filters.push(format!("{filter}[s{n}]"));
        Stream::Label(n)
    }

    /// A node that reads several streams, such as `amix`.
    pub(super) fn combine(&mut self, streams: &[Stream], filter: String) -> Stream {
        let n = self.filters.len();
        let pads: String = streams.iter().map(Stream::pad).collect();
        self.filters.push(format!("{pads}{filter}[s{n}]"));
        Stream::Label(n)
    }
}

/// One source cut for the export.
#[derive(Debug, Clone, PartialEq)]
pub struct PieceInput {
    pub path: String,
    pub start_s: f64,
    pub dur_s: f64,
    /// Number of audio streams the source has.
    pub audio_streams: usize,
    pub levels: Vec<Level>,
}

/// `volume` percent for one audio position between two times inside a piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    pub position: usize,
    pub from_s: f64,
    pub to_s: f64,
    pub volume: u32,
}

#[derive(Debug, Clone)]
pub struct ExactJob {
    pub pieces: Vec<PieceInput>,
    /// Audio positions that reach the file.
    pub slots: Vec<Slot>,
    pub mixdown: bool,
    pub size: (u32, u32),
    /// Output frame rate (the first piece's), as a ratio.
    pub fps: (i32, i32),
    pub codec: Codec,
    /// ffmpeg encoder name (`h264_nvenc`, `libopenh264`...).
    pub encoder: String,
    pub bitrate_kbps: u32,
    /// The bitrate is a size limit: keep the encoder's rate control close to it.
    pub strict_rate: bool,
    pub container: Container,
    /// File the encoder writes (the `.tmp` beside the final name).
    pub output: String,
}

impl ExactJob {
    /// Audio tracks in the finished file.
    pub fn audio_tracks(&self) -> usize {
        match (self.slots.is_empty(), self.mixdown) {
            (true, _) => 0,
            (false, true) => 1,
            (false, false) => self.slots.len(),
        }
    }

    pub fn total_s(&self) -> f64 {
        self.pieces.iter().map(|p| p.dur_s).sum()
    }
}

/// Target video bitrate for a quality choice, from bits per pixel per frame.
pub fn bitrate_kbps(quality: Quality, codec: Codec, (w, h): (u32, u32), fps: f64) -> u32 {
    let bpp = match quality {
        Quality::High => 0.12,
        Quality::Standard => 0.07,
        Quality::Small => 0.035,
    };
    // Newer codecs hold the same look with fewer bits.
    let efficiency = match codec {
        Codec::H264 => 1.0,
        Codec::Hevc => 0.75,
        Codec::Av1 => 0.65,
    };
    let kbps = f64::from(w) * f64::from(h) * fps.max(1.0) * bpp * efficiency / 1000.0;
    kbps.clamp(MIN_KBPS, MAX_KBPS).round() as u32
}

fn fps_value(fps: (i32, i32)) -> f64 {
    if fps.1 > 0 {
        f64::from(fps.0) / f64::from(fps.1)
    } else {
        30.0
    }
}

fn piece_video(g: &mut Graph, k: usize, (w, h): (u32, u32), fps: (i32, i32)) -> Stream {
    let v = Stream::Input(format!("{k}:v:0"));
    let v = g.apply(v, format!("fps={}/{}", fps.0, fps.1));
    // Fit inside the output frame and letterbox, so mixed sizes and aspect ratios never stretch.
    g.apply(
        v,
        format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p"
        ),
    )
}

/// One audio position of one piece: the source stream with its volume, or silence.
fn piece_slot(g: &mut Graph, k: usize, piece: &PieceInput, slot: &Slot) -> Option<Stream> {
    if slot.position >= piece.audio_streams {
        return None;
    }
    let mut a = Stream::Input(format!("{k}:a:{}", slot.position));
    if slot.volume != 100 {
        a = g.apply(a, format!("volume={:.2}", f64::from(slot.volume) / 100.0));
    }
    let a = g.apply(
        a,
        format!("aresample={AUDIO_RATE},aformat=sample_fmts=fltp:channel_layouts=stereo"),
    );
    Some(piece_levels(g, a, piece, slot.position))
}

/// Applies a piece's muted, deleted and re-levelled clips of one track, one `volume` filter
/// per distinct volume. Each is switched on only inside its own ranges.
fn piece_levels(g: &mut Graph, mut a: Stream, piece: &PieceInput, position: usize) -> Stream {
    let mut by_volume = std::collections::BTreeMap::<u32, Vec<String>>::new();
    for l in piece.levels.iter().filter(|l| l.position == position) {
        by_volume
            .entry(l.volume)
            .or_default()
            .push(format!("gte(t,{:.4})*lt(t,{:.4})", l.from_s, l.to_s));
    }
    if by_volume.is_empty() {
        return a;
    }
    a = g.apply(a, format!("asetnsamples=n={LEVEL_FRAME_SAMPLES}:p=0"));
    for (volume, ranges) in by_volume {
        for chunk in ranges.chunks(RANGES_PER_FILTER) {
            a = g.apply(
                a,
                format!("volume={:.2}:enable='{}'", f64::from(volume) / 100.0, chunk.join("+")),
            );
        }
    }
    a
}

fn silence(g: &mut Graph, piece: &PieceInput) -> Stream {
    g.source(format!("anullsrc=r={AUDIO_RATE}:cl=stereo:d={:.4}", piece.dur_s))
}

/// Metadata title for an output audio track.
fn title_args(args: &mut Vec<String>, index: usize, title: &str) {
    let clean: String = title.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return;
    }
    for key in ["title", "handler_name"] {
        args.extend([format!("-metadata:s:a:{index}"), format!("{key}={clean}")]);
    }
}

fn video_encoder_args(job: &ExactJob) -> Vec<String> {
    let k = job.bitrate_kbps;
    let mut a: Vec<String> = vec!["-c:v".into(), job.encoder.clone()];
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| (*s).to_string()));
    if job.encoder.contains("nvenc") {
        push(&["-preset", "p5", "-rc", "vbr"]);
        if job.strict_rate {
            push(&["-b:v", &format!("{k}k"), "-maxrate", &format!("{}k", k + k / 10)]);
            push(&["-bufsize", &format!("{}k", k * 2)]);
        } else {
            push(&["-b:v", &format!("{k}k"), "-maxrate", &format!("{}k", k + k / 2)]);
        }
    } else if job.encoder == "libsvtav1" {
        push(&["-preset", "8", "-b:v", &format!("{k}k")]);
    } else {
        push(&["-b:v", &format!("{k}k")]);
    }
    // A keyframe every two seconds keeps a later lossless cut of the result precise.
    let gop = (fps_value(job.fps) * 2.0).round().clamp(1.0, 600.0) as u32;
    push(&["-g", &gop.to_string()]);
    if job.codec == Codec::Hevc && job.container == Container::Mp4 {
        push(&["-tag:v", "hvc1"]);
    }
    a
}

pub fn build_args(job: &ExactJob) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    for p in &job.pieces {
        args.extend(tools::INPUT_GUARD.map(String::from));
        args.extend([
            "-ss".into(),
            format!("{:.4}", p.start_s),
            "-t".into(),
            format!("{:.4}", p.dur_s),
            "-i".into(),
            p.path.clone(),
        ]);
    }

    let mut g = Graph::default();
    let mut joined = String::new();
    for (k, piece) in job.pieces.iter().enumerate() {
        joined.push_str(&piece_video(&mut g, k, job.size, job.fps).pad());
        if job.slots.is_empty() {
            continue;
        }
        if job.mixdown {
            let mut parts: Vec<Stream> = job
                .slots
                .iter()
                .filter_map(|s| piece_slot(&mut g, k, piece, s))
                .collect();
            let mixed = match parts.len() {
                0 => silence(&mut g, piece),
                1 => parts.remove(0),
                n => g.combine(&parts, format!("amix=inputs={n}:normalize=0")),
            };
            joined.push_str(&mixed.pad());
        } else {
            for slot in &job.slots {
                let a = piece_slot(&mut g, k, piece, slot).unwrap_or_else(|| silence(&mut g, piece));
                joined.push_str(&a.pad());
            }
        }
    }
    let n_audio = job.audio_tracks();
    let outputs: String = std::iter::once("[outv]".to_string())
        .chain((0..n_audio).map(|i| format!("[outa{i}]")))
        .collect();
    g.filters.push(format!(
        "{joined}concat=n={}:v=1:a={n_audio}{outputs}",
        job.pieces.len()
    ));
    args.extend(["-filter_complex".into(), g.filters.join(";")]);

    args.extend(["-map".into(), "[outv]".into()]);
    for i in 0..n_audio {
        args.extend(["-map".into(), format!("[outa{i}]")]);
    }
    args.extend(["-map_chapters".into(), "-1".into()]);

    args.extend(video_encoder_args(job));
    if n_audio == 0 {
        args.push("-an".into());
    } else {
        let codec = if job.container == Container::Mkv {
            "libopus"
        } else {
            "aac"
        };
        args.extend([
            "-c:a".into(),
            codec.into(),
            "-b:a".into(),
            AUDIO_BITRATE.into(),
            "-ar".into(),
            AUDIO_RATE.to_string(),
        ]);
        if job.mixdown {
            title_args(&mut args, 0, "Mix");
        } else {
            for (i, slot) in job.slots.iter().enumerate() {
                title_args(&mut args, i, &slot.title);
            }
        }
    }
    match job.container {
        Container::Mp4 => args.extend(["-movflags".into(), "+faststart".into(), "-f".into(), "mp4".into()]),
        Container::Mkv => args.extend(["-f".into(), "matroska".into()]),
    }
    args.push("-y".into());
    args.push(job.output.clone());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(path: &str, audio: usize) -> PieceInput {
        PieceInput {
            path: path.into(),
            start_s: 1.0,
            dur_s: 2.0,
            audio_streams: audio,
            levels: vec![],
        }
    }

    fn slot(position: usize, volume: u32, title: &str) -> Slot {
        Slot {
            position,
            volume,
            title: title.into(),
        }
    }

    fn job(pieces: Vec<PieceInput>, slots: Vec<Slot>) -> ExactJob {
        ExactJob {
            pieces,
            slots,
            mixdown: false,
            size: (1920, 1080),
            fps: (30, 1),
            codec: Codec::H264,
            encoder: "libopenh264".into(),
            bitrate_kbps: 5000,
            strict_rate: false,
            container: Container::Mp4,
            output: "out.mp4.tmp".into(),
        }
    }

    fn graph(args: &[String]) -> String {
        args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1].clone()
    }

    #[test]
    fn gives_each_piece_its_own_seeked_input() {
        let args = build_args(&job(
            vec![piece("a.mkv", 0), piece("b.mkv", 0), piece("a.mkv", 0)],
            vec![],
        ));
        assert_eq!(args.iter().filter(|a| *a == "-i").count(), 3);
        assert_eq!(
            args.windows(6)
                .filter(|w| w[0] == "-ss" && w[2] == "-t" && w[4] == "-i")
                .count(),
            3
        );
        assert!(graph(&args).contains("concat=n=3:v=1:a=0"));
        assert_eq!(
            &args[..10],
            [
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "mov,mp4,m4a,matroska,webm",
                "-ss",
                "1.0000",
                "-t",
                "2.0000",
                "-i",
                "a.mkv"
            ]
        );
        assert_eq!(args.iter().filter(|a| *a == "-protocol_whitelist").count(), 3);
    }

    #[test]
    fn keeps_audio_tracks_separate_and_fills_gaps_with_silence() {
        let args = build_args(&job(
            vec![piece("a.mkv", 2), piece("b.mkv", 1)],
            vec![slot(0, 100, "Game"), slot(1, 100, "Mic")],
        ));
        let g = graph(&args);
        assert!(g.contains("concat=n=2:v=1:a=2[outv][outa0][outa1]"), "{g}");
        assert_eq!(g.matches("anullsrc").count(), 1, "only piece 2 lacks the Mic: {g}");
        assert!(g.contains("anullsrc=r=48000:cl=stereo:d=2.0000"));
        assert_eq!(args.iter().filter(|a| a.starts_with("[outa")).count(), 2);
        assert!(g.contains("[1:a:0]"));
        assert!(!g.contains("[1:a:1]"), "{g}");
    }

    #[test]
    fn titles_are_carried_to_the_output_tracks() {
        let args = build_args(&job(
            vec![piece("a.mkv", 2)],
            vec![slot(0, 100, "Game"), slot(1, 100, "Mic")],
        ));
        let joined = args.join(" ");
        assert!(joined.contains("-metadata:s:a:0 title=Game"), "{joined}");
        assert!(joined.contains("-metadata:s:a:1 handler_name=Mic"), "{joined}");
    }

    #[test]
    fn volume_is_applied_only_when_it_is_not_one_hundred() {
        let g = graph(&build_args(&job(
            vec![piece("a.mkv", 2)],
            vec![slot(0, 50, "A"), slot(1, 100, "B")],
        )));
        assert_eq!(g.matches("volume=0.50").count(), 1);
        assert_eq!(g.matches("volume=").count(), 1);
        let loud = graph(&build_args(&job(vec![piece("a.mkv", 1)], vec![slot(0, 200, "A")])));
        assert!(loud.contains("volume=2.00"));
    }

    #[test]
    fn muted_and_re_levelled_clips_switch_volume_inside_their_ranges() {
        let mut cut = piece("a.mkv", 2);
        let level = |position, from_s, to_s, volume| Level {
            position,
            from_s,
            to_s,
            volume,
        };
        cut.levels = vec![level(1, 0.0, 0.5, 0), level(1, 1.0, 1.5, 0), level(1, 1.5, 2.0, 50)];
        let g = graph(&build_args(&job(
            vec![cut, piece("b.mkv", 2)],
            vec![slot(0, 100, "A"), slot(1, 100, "B")],
        )));
        assert!(
            g.contains("volume=0.00:enable='gte(t,0.0000)*lt(t,0.5000)+gte(t,1.0000)*lt(t,1.5000)'"),
            "{g}"
        );
        assert!(g.contains("volume=0.50:enable='gte(t,1.5000)*lt(t,2.0000)'"), "{g}");
        assert_eq!(
            g.matches("asetnsamples=n=480:p=0").count(),
            1,
            "only the edited track: {g}"
        );
        assert_eq!(g.matches("enable=").count(), 2, "{g}");
    }

    #[test]
    fn many_ranges_are_spread_over_several_filters() {
        let mut p = piece("a.mkv", 1);
        p.levels = (0..70)
            .map(|i| Level {
                position: 0,
                from_s: f64::from(i),
                to_s: f64::from(i) + 0.5,
                volume: 0,
            })
            .collect();
        let g = graph(&build_args(&job(vec![p], vec![slot(0, 100, "A")])));
        assert_eq!(g.matches("enable=").count(), 3, "{g}");
    }

    #[test]
    fn mixdown_mixes_each_piece_before_concat_into_one_track() {
        let mut j = job(
            vec![piece("a.mkv", 2), piece("b.mkv", 1)],
            vec![slot(0, 100, "Game"), slot(1, 80, "Mic")],
        );
        j.mixdown = true;
        let args = build_args(&j);
        let g = graph(&args);
        assert_eq!(
            g.matches("amix=inputs=2:normalize=0").count(),
            1,
            "piece 2 has one source: {g}"
        );
        assert!(g.contains("concat=n=2:v=1:a=1[outv][outa0]"), "{g}");
        assert!(g.find("amix").unwrap() < g.find("concat").unwrap());
        assert_eq!(args.iter().filter(|a| a.starts_with("[outa")).count(), 1);
        assert!(args.join(" ").contains("-metadata:s:a:0 title=Mix"));
    }

    #[test]
    fn mixdown_of_a_piece_with_no_audio_is_silence() {
        let mut j = job(vec![piece("a.mkv", 1), piece("b.mkv", 0)], vec![slot(0, 100, "A")]);
        j.mixdown = true;
        let g = graph(&build_args(&j));
        assert_eq!(g.matches("anullsrc").count(), 1, "{g}");
        assert_eq!(g.matches("amix").count(), 0);
    }

    #[test]
    fn silent_exports_have_no_audio_output() {
        let args = build_args(&job(vec![piece("a.mkv", 0)], vec![]));
        assert!(args.contains(&"-an".to_string()));
        assert!(!args.contains(&"-c:a".to_string()));
        assert!(!args.contains(&"-metadata:s:a:0".to_string()));
    }

    #[test]
    fn fits_every_piece_into_one_letterboxed_frame_at_the_first_rate() {
        let mut j = job(vec![piece("a.mkv", 0), piece("b.mkv", 0)], vec![]);
        j.fps = (30000, 1001);
        let g = graph(&build_args(&j));
        assert_eq!(
            g.matches("scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p")
                .count(),
            2,
            "{g}"
        );
        assert_eq!(g.matches("fps=30000/1001").count(), 2);
    }

    #[test]
    fn paths_stay_out_of_the_filter_graph() {
        let args = build_args(&job(vec![piece("C:\\a b\\it's;[x].mkv", 1)], vec![slot(0, 100, "T")]));
        let g = graph(&args);
        assert!(!g.contains("a b") && !g.contains("it's"), "{g}");
        assert!(args.contains(&"C:\\a b\\it's;[x].mkv".to_string()));
    }

    #[test]
    fn nvenc_gets_its_vbr_options_and_others_a_plain_bitrate() {
        let mut j = job(vec![piece("a.mkv", 0)], vec![]);
        j.encoder = "h264_nvenc".into();
        let a = build_args(&j).join(" ");
        assert!(
            a.contains("-c:v h264_nvenc -preset p5 -rc vbr -b:v 5000k -maxrate 7500k"),
            "{a}"
        );
        j.encoder = "h264_amf".into();
        let a = build_args(&j).join(" ");
        assert!(a.contains("-c:v h264_amf -b:v 5000k"), "{a}");
        assert!(!a.contains("-preset"));
        j.encoder = "libsvtav1".into();
        assert!(build_args(&j).join(" ").contains("-c:v libsvtav1 -preset 8 -b:v 5000k"));
    }

    #[test]
    fn a_size_limit_keeps_nvenc_close_to_the_bitrate() {
        let mut j = job(vec![piece("a.mkv", 0)], vec![]);
        j.encoder = "h264_nvenc".into();
        j.strict_rate = true;
        let a = build_args(&j).join(" ");
        assert!(a.contains("-b:v 5000k -maxrate 5500k -bufsize 10000k"), "{a}");
    }

    #[test]
    fn hevc_in_mp4_is_tagged_hvc1_and_mkv_uses_opus() {
        let mut j = job(vec![piece("a.mkv", 1)], vec![slot(0, 100, "A")]);
        j.codec = Codec::Hevc;
        j.encoder = "hevc_nvenc".into();
        let mp4 = build_args(&j).join(" ");
        assert!(mp4.contains("-tag:v hvc1"), "{mp4}");
        assert!(mp4.contains("-c:a aac -b:a 128k"));
        assert!(mp4.ends_with("-movflags +faststart -f mp4 -y out.mp4.tmp"), "{mp4}");
        j.container = Container::Mkv;
        j.output = "out.mkv.tmp".into();
        let mkv = build_args(&j).join(" ");
        assert!(!mkv.contains("hvc1"));
        assert!(mkv.contains("-c:a libopus"));
        assert!(mkv.ends_with("-f matroska -y out.mkv.tmp"), "{mkv}");
    }

    #[test]
    fn keyframes_come_every_two_seconds() {
        let mut j = job(vec![piece("a.mkv", 0)], vec![]);
        j.fps = (60, 1);
        assert!(build_args(&j).join(" ").contains("-g 120"));
    }

    #[test]
    fn quality_maps_to_bitrate_from_size_and_rate() {
        let hd = (1920, 1080);
        assert_eq!(bitrate_kbps(Quality::Standard, Codec::H264, hd, 30.0), 4355);
        assert_eq!(bitrate_kbps(Quality::High, Codec::H264, hd, 30.0), 7465);
        assert_eq!(bitrate_kbps(Quality::Small, Codec::H264, hd, 30.0), 2177);
        assert!(bitrate_kbps(Quality::Standard, Codec::Hevc, hd, 30.0) < 4355);
        assert!(
            bitrate_kbps(Quality::Standard, Codec::Av1, hd, 30.0)
                < bitrate_kbps(Quality::Standard, Codec::Hevc, hd, 30.0)
        );
        assert_eq!(
            bitrate_kbps(Quality::Small, Codec::Av1, (320, 240), 10.0),
            1000,
            "floor"
        );
        assert_eq!(
            bitrate_kbps(Quality::High, Codec::H264, (7680, 4320), 120.0),
            80000,
            "ceiling"
        );
    }

    #[test]
    fn counts_audio_tracks_and_total_length() {
        let mut j = job(
            vec![piece("a", 2), piece("b", 2)],
            vec![slot(0, 100, ""), slot(1, 100, "")],
        );
        assert_eq!(j.audio_tracks(), 2);
        j.mixdown = true;
        assert_eq!(j.audio_tracks(), 1);
        j.slots.clear();
        assert_eq!(j.audio_tracks(), 0);
        assert!((j.total_s() - 4.0).abs() < 1e-9);
    }
}
