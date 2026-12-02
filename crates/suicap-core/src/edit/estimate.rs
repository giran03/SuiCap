//! Output size shown in the export panel.

use super::{
    export::{audio_track_count, exact_bitrate_kbps},
    ffmpeg::args::AUDIO_KBPS,
    model::{Mode, Plan},
};

/// Estimated size of the finished file in bytes.
///
/// Lossless: each source's byte rate times the piece length. Exact: the chosen video
/// bitrate times the length, plus 128 kbps per audio track.
pub fn estimate_bytes(plan: &Plan) -> u64 {
    let bytes = match plan.req.mode {
        Mode::Lossless => plan
            .pieces
            .iter()
            .map(|p| {
                let size = std::fs::metadata(&p.path).map_or(0, |m| m.len()) as f64;
                if p.info.duration > 0.0 {
                    size * p.dur_s / p.info.duration
                } else {
                    0.0
                }
            })
            .sum(),
        Mode::Exact => {
            let tracks = audio_track_count(plan);
            let kbps = f64::from(exact_bitrate_kbps(plan)) + f64::from(AUDIO_KBPS) * tracks as f64;
            kbps * 1000.0 / 8.0 * plan.total_s
        }
    };
    bytes.max(0.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::super::model::{
        AudioMode, Codec, Container, ExportRequest, Quality, Resolution, TrackEdit,
        testutil::{info, piece},
    };
    use super::*;

    fn plan(mode: Mode, audio: AudioMode, tracks: Vec<TrackEdit>) -> Plan {
        let i = info(1920, 1080, (30, 1), &[("aac", "A"), ("aac", "B")]);
        Plan {
            req: ExportRequest {
                pieces: vec![],
                mode,
                container: Container::Mp4,
                codec: Codec::H264,
                size: Resolution::Original,
                quality: Quality::Standard,
                audio,
                tracks,
                out_dir: None,
                target_mb: None,
            },
            pieces: vec![piece("Z:/none.mp4", 0, 300, i.clone()), piece("Z:/none.mp4", 0, 300, i)],
            total_s: 20.0,
        }
    }

    #[test]
    fn exact_is_bitrate_times_length_plus_audio() {
        let p = plan(Mode::Exact, AudioMode::Separate, vec![]);
        // 4355 kbps video + 2 x 128 kbps audio for 20 s.
        assert_eq!(estimate_bytes(&p), ((4355.0 + 256.0) * 1000.0 / 8.0 * 20.0) as u64);
        let mix = plan(Mode::Exact, AudioMode::Mixdown, vec![]);
        assert_eq!(estimate_bytes(&mix), ((4355.0 + 128.0) * 1000.0 / 8.0 * 20.0) as u64);
        let muted = plan(
            Mode::Exact,
            AudioMode::Separate,
            vec![
                TrackEdit {
                    position: 0,
                    mute: true,
                    volume: 100,
                },
                TrackEdit {
                    position: 1,
                    mute: true,
                    volume: 100,
                },
            ],
        );
        assert_eq!(estimate_bytes(&muted), (4355.0 * 1000.0 / 8.0 * 20.0) as u64);
    }

    #[test]
    fn lossless_scales_the_source_size_by_the_piece_length() {
        let dir = std::env::temp_dir().join(format!("suicap-estimate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.mp4");
        std::fs::write(&f, vec![0u8; 10_000]).unwrap();
        let mut p = plan(Mode::Lossless, AudioMode::Separate, vec![]);
        for piece in &mut p.pieces {
            piece.path = f.clone();
            // 10 s clip, a 10 s piece (300 frames at 30 fps) is the whole file.
        }
        assert_eq!(estimate_bytes(&p), 20_000);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
