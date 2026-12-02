//! Video editor backend (plan "SuiCap Editor"): media probing, keyframe index and the
//! bundled ffmpeg locator. No Tauri dependency.

pub mod audio_x;
pub mod compat;
pub mod estimate;
pub mod export;
pub mod ffmpeg;
pub mod keyframes;
pub mod lossless;
pub mod model;
pub mod probe;
pub mod thumb;
pub mod tools;

use std::{ffi::CString, path::Path};

use crate::mux::{self, InFormat};
use ffmpeg_sys_next as ffi;

/// Opens `path` through the media whitelist and reads its stream info.
pub(crate) fn open(path: &Path) -> Result<InFormat, String> {
    let cpath = path
        .to_str()
        .and_then(|s| CString::new(s).ok())
        .ok_or_else(|| format!("unsupported path {}", path.display()))?;
    // SAFETY: `cpath` is a valid C string; the guard closes the input on every exit path.
    unsafe {
        let ctx = mux::open_media(&cpath).map_err(|e| e.to_string())?;
        mux::check(
            "avformat_find_stream_info",
            ffi::avformat_find_stream_info(ctx.0, std::ptr::null_mut()),
        )
        .map_err(|e| e.to_string())?;
        Ok(ctx)
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;

    use super::tools;

    pub(crate) fn make_clip(name: &str, ext: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("suicap-edit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join(format!("clip.{ext}"));
        let status = tools::command()
            .expect("vendored ffmpeg.exe")
            .args(["-v", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc=size=320x240:rate=30:duration=4"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=4"])
            .args(["-f", "lavfi", "-i", "sine=frequency=880:duration=4"])
            .args(["-map", "0:v", "-map", "1:a", "-map", "2:a"])
            .args(["-c:v", "libopenh264", "-g", "30", "-b:v", "500k"])
            .args(["-c:a", "aac"])
            .args(["-metadata:s:a:0", "title=Mix", "-metadata:s:a:1", "title=Mic"])
            .args([
                "-metadata:s:a:0",
                "handler_name=Mix",
                "-metadata:s:a:1",
                "handler_name=Mic",
            ]) // MP4 keeps this one
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success(), "ffmpeg could not generate the test clip");
        out
    }
}
