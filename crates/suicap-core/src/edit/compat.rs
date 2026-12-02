//! Can these pieces be joined without re-encoding? A stream-copy join needs every source
//! to carry the same kind of stream: same container family, video codec and codec setup
//! (extradata), picture size, frame rate, and the same audio streams.

use std::{ffi::CStr, path::Path};

use ffmpeg_sys_next as ffi;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Compat {
    pub lossless: bool,
    /// A short sentence for the user when `lossless` is false.
    pub reason: Option<String>,
}

/// What must match between pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// "mp4" (mp4, mov, m4a) or "matroska" (mkv, webm).
    pub family: String,
    pub video_codec: String,
    pub extradata: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub fps_num: i32,
    pub fps_den: i32,
    pub audio_codecs: Vec<String>,
}

fn family_of(format_names: &str) -> &'static str {
    if format_names.split(',').any(|n| n == "matroska" || n == "webm") {
        "matroska"
    } else {
        "mp4"
    }
}

fn same_rate(a: &Signature, b: &Signature) -> bool {
    (a.fps_num as i64) * (b.fps_den as i64) == (b.fps_num as i64) * (a.fps_den as i64)
}

fn fps_text(s: &Signature) -> String {
    if s.fps_den <= 0 {
        return "?".into();
    }
    let v = s.fps_num as f64 / s.fps_den as f64;
    let t = format!("{v:.3}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn family_label(f: &str) -> &'static str {
    if f == "matroska" { "MKV" } else { "MP4" }
}

/// Pure comparison of every signature against the first one.
pub fn compare(sigs: &[Signature]) -> Compat {
    let no = |reason: String| Compat {
        lossless: false,
        reason: Some(reason),
    };
    let Some(first) = sigs.first() else {
        return no("Add at least one piece.".into());
    };
    for (i, s) in sigs.iter().enumerate().skip(1) {
        let n = i + 1;
        if s.family != first.family {
            return no(format!(
                "Clip {n} is {}; the others are {}.",
                family_label(&s.family),
                family_label(&first.family)
            ));
        }
        if s.video_codec != first.video_codec {
            return no(format!(
                "Clip {n} uses {} video; the others use {}.",
                s.video_codec, first.video_codec
            ));
        }
        if (s.width, s.height) != (first.width, first.height) {
            return no(format!(
                "Clip {n} is {}\u{d7}{}; the others are {}\u{d7}{}.",
                s.width, s.height, first.width, first.height
            ));
        }
        if !same_rate(s, first) {
            return no(format!(
                "Clip {n} runs at {} fps; the others at {} fps.",
                fps_text(s),
                fps_text(first)
            ));
        }
        if s.audio_codecs.len() != first.audio_codecs.len() {
            return no(format!(
                "Clip {n} has {} audio tracks; the others have {}.",
                s.audio_codecs.len(),
                first.audio_codecs.len()
            ));
        }
        if s.audio_codecs != first.audio_codecs {
            return no(format!("Clip {n} has different audio formats than the others."));
        }
        if s.extradata != first.extradata {
            return no(format!("Clip {n} was encoded with different settings than the others."));
        }
    }
    Compat {
        lossless: true,
        reason: None,
    }
}

/// Reads the signature of one file natively.
pub fn signature(path: &Path) -> Result<Signature, String> {
    let ctx = super::open(path)?;
    // SAFETY: `ctx` is an open, stream-probed input owned by the guard; every pointer read
    // below belongs to it and stays valid until the guard drops.
    unsafe {
        let fmt = &*ctx.0;
        let name = if fmt.iformat.is_null() {
            String::new()
        } else {
            CStr::from_ptr((*fmt.iformat).name).to_string_lossy().into_owned()
        };
        let mut video = None;
        let mut audio_codecs = Vec::new();
        for i in 0..fmt.nb_streams as usize {
            let st = &**fmt.streams.add(i);
            let par = &*st.codecpar;
            match par.codec_type {
                ffi::AVMediaType::AVMEDIA_TYPE_VIDEO
                    if video.is_none() && st.disposition & ffi::AV_DISPOSITION_ATTACHED_PIC == 0 =>
                {
                    video = Some(i);
                }
                ffi::AVMediaType::AVMEDIA_TYPE_AUDIO => {
                    audio_codecs.push(
                        CStr::from_ptr(ffi::avcodec_get_name(par.codec_id))
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
                _ => {}
            }
        }
        let i = video.ok_or_else(|| "the file has no video".to_string())?;
        let st = &**fmt.streams.add(i);
        let par = &*st.codecpar;
        let extradata = if par.extradata.is_null() || par.extradata_size <= 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(par.extradata, par.extradata_size as usize).to_vec()
        };
        let rate = if st.avg_frame_rate.num > 0 && st.avg_frame_rate.den > 0 {
            st.avg_frame_rate
        } else {
            st.r_frame_rate
        };
        Ok(Signature {
            family: family_of(&name).into(),
            video_codec: CStr::from_ptr(ffi::avcodec_get_name(par.codec_id))
                .to_string_lossy()
                .into_owned(),
            extradata,
            width: par.width.max(0) as u32,
            height: par.height.max(0) as u32,
            fps_num: rate.num,
            fps_den: rate.den,
            audio_codecs,
        })
    }
}

/// Checks the sources in piece order (a source used twice is read once).
pub fn check(paths: &[std::path::PathBuf]) -> Result<Compat, String> {
    let mut cache: Vec<(&Path, Signature)> = Vec::new();
    let mut sigs = Vec::with_capacity(paths.len());
    for (i, p) in paths.iter().enumerate() {
        if let Some((_, s)) = cache.iter().find(|(q, _)| *q == p.as_path()) {
            sigs.push(s.clone());
            continue;
        }
        let s = signature(p).map_err(|e| format!("Clip {}: {e}", i + 1))?;
        cache.push((p, s.clone()));
        sigs.push(s);
    }
    Ok(compare(&sigs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig() -> Signature {
        Signature {
            family: "mp4".into(),
            video_codec: "h264".into(),
            extradata: vec![1, 2, 3],
            width: 1920,
            height: 1080,
            fps_num: 60,
            fps_den: 1,
            audio_codecs: vec!["aac".into(), "aac".into()],
        }
    }

    #[test]
    fn identical_sources_join_losslessly() {
        let c = compare(&[sig(), sig(), sig()]);
        assert_eq!(
            c,
            Compat {
                lossless: true,
                reason: None
            }
        );
        assert!(compare(&[sig()]).lossless);
    }

    #[test]
    fn equal_rates_compare_as_ratios() {
        let mut b = sig();
        b.fps_num = 120;
        b.fps_den = 2;
        assert!(compare(&[sig(), b]).lossless);
    }

    #[test]
    fn size_mismatch_names_the_clip_and_both_sizes() {
        let mut b = sig();
        b.width = 1280;
        b.height = 720;
        let c = compare(&[sig(), sig(), b]);
        assert!(!c.lossless);
        assert_eq!(
            c.reason.as_deref(),
            Some("Clip 3 is 1280\u{d7}720; the others are 1920\u{d7}1080.")
        );
    }

    #[test]
    fn each_rule_has_its_own_reason() {
        type Edit = Box<dyn Fn(&mut Signature)>;
        let cases: Vec<(Edit, &str)> = vec![
            (Box::new(|s| s.family = "matroska".into()), "MKV"),
            (Box::new(|s| s.video_codec = "hevc".into()), "hevc video"),
            (
                Box::new(|s| {
                    s.fps_num = 30000;
                    s.fps_den = 1001;
                }),
                "29.97 fps",
            ),
            (
                Box::new(|s| s.audio_codecs.pop().map(|_| ()).unwrap_or(())),
                "1 audio tracks",
            ),
            (Box::new(|s| s.audio_codecs[1] = "opus".into()), "audio formats"),
            (Box::new(|s| s.extradata = vec![9]), "different settings"),
        ];
        for (edit, needle) in cases {
            let mut b = sig();
            edit(&mut b);
            let c = compare(&[sig(), b]);
            assert!(!c.lossless, "{needle}");
            assert!(c.reason.unwrap().contains(needle), "{needle}");
        }
    }

    #[test]
    fn family_comes_from_the_format_name() {
        assert_eq!(family_of("matroska,webm"), "matroska");
        assert_eq!(family_of("mov,mp4,m4a,3gp,3g2,mj2"), "mp4");
    }

    #[test]
    fn empty_input_is_not_lossless() {
        assert!(!compare(&[]).lossless);
    }
}
