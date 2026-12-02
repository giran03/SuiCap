//! Which video encoders the bundled `ffmpeg.exe` can really use on this machine.
//!
//! A name in `ffmpeg -encoders` is not enough (NVENC is listed on every PC), so each
//! candidate encodes one tiny frame. The result is cached for the session.

use std::{process::Stdio, sync::OnceLock};

use serde::Serialize;

use super::super::{model::Codec, tools};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Encoder {
    pub codec: Codec,
    pub encoder: String,
    /// A vendor GPU encoder (NVENC, AMF, Quick Sync).
    pub hardware: bool,
}

/// Candidates per codec, best first: vendor GPU, then Media Foundation, then software.
const CANDIDATES: &[(Codec, &[&str])] = &[
    (
        Codec::H264,
        &["h264_nvenc", "h264_amf", "h264_qsv", "h264_mf", "libopenh264"],
    ),
    (
        Codec::Hevc,
        &["hevc_nvenc", "hevc_amf", "hevc_qsv", "hevc_mf", "libkvazaar"],
    ),
    (Codec::Av1, &["av1_nvenc", "av1_amf", "av1_qsv", "av1_mf", "libsvtav1"]),
];

fn is_hardware(name: &str) -> bool {
    ["nvenc", "amf", "qsv"].iter().any(|k| name.contains(k))
}

/// Whether `encoder` turns one 256x256 frame into a packet.
fn works(encoder: &str) -> bool {
    let Some(mut cmd) = tools::command() else {
        return false;
    };
    cmd.args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", "color=s=256x256:d=0.1"])
        .args([
            "-frames:v",
            "1",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn detect() -> Vec<Encoder> {
    // Starting a GPU encoder takes a moment, so all candidates are tried at once.
    let handles: Vec<_> = CANDIDATES
        .iter()
        .flat_map(|(codec, names)| names.iter().map(move |n| (*codec, *n)))
        .map(|(codec, name)| (codec, name, std::thread::spawn(move || works(name))))
        .collect();
    handles
        .into_iter()
        .filter_map(|(codec, name, h)| {
            h.join().unwrap_or(false).then(|| Encoder {
                codec,
                encoder: name.to_string(),
                hardware: is_hardware(name),
            })
        })
        .collect()
}

static CACHE: OnceLock<Vec<Encoder>> = OnceLock::new();

/// Usable encoders, grouped by codec (H.264, HEVC, AV1), best first inside each group.
/// Empty without `ffmpeg.exe`.
pub fn available() -> &'static [Encoder] {
    CACHE.get_or_init(|| {
        if tools::ffmpeg_path().is_some() {
            detect()
        } else {
            Vec::new()
        }
    })
}

/// The best usable encoder for `codec`.
pub fn best(codec: Codec) -> Option<&'static Encoder> {
    available().iter().find(|e| e.codec == codec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_vendor_gpu_encoders_count_as_hardware() {
        assert!(is_hardware("h264_nvenc"));
        assert!(is_hardware("av1_amf"));
        assert!(is_hardware("hevc_qsv"));
        assert!(!is_hardware("h264_mf"));
        assert!(!is_hardware("libopenh264"));
    }

    #[test]
    fn every_codec_has_a_software_or_mf_fallback_listed_last() {
        for (_, names) in CANDIDATES {
            assert!(!is_hardware(names[names.len() - 1]));
        }
    }

    #[test]
    fn json_shape_is_codec_encoder_hardware() {
        let e = Encoder {
            codec: Codec::Hevc,
            encoder: "hevc_nvenc".into(),
            hardware: true,
        };
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"codec":"hevc","encoder":"hevc_nvenc","hardware":true}"#
        );
    }

    /// Needs the vendored ffmpeg: `cargo test -p suicap-core encoders -- --ignored`.
    #[test]
    #[ignore]
    fn detects_at_least_one_h264_encoder() {
        let all = available();
        eprintln!("{all:?}");
        assert!(best(Codec::H264).is_some(), "{all:?}");
    }
}
