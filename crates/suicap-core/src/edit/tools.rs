//! Locates the bundled `ffmpeg.exe`. Never searches PATH, so a stray ffmpeg is never run.

use std::{
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Keeps long encodes from taking CPU time away from the capture pipeline.
pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
const EXE: &str = "ffmpeg.exe";

fn in_dir(dir: &Path) -> Option<PathBuf> {
    let p = dir.join(EXE);
    p.is_file().then_some(p)
}

/// `ffmpeg.exe` next to the app, or (debug builds only) in `vendor/ffmpeg/bin`.
pub fn ffmpeg_path() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().and_then(in_dir));
    if beside.is_some() {
        return beside;
    }
    if cfg!(debug_assertions) {
        return in_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/ffmpeg/bin"));
    }
    None
}

/// A ready `ffmpeg.exe` command that opens no console window.
pub fn command() -> Option<Command> {
    command_with_flags(0)
}

/// Like [`command`], with extra process creation flags (e.g. [`BELOW_NORMAL_PRIORITY_CLASS`]).
pub fn command_with_flags(extra: u32) -> Option<Command> {
    let mut cmd = Command::new(ffmpeg_path()?);
    cmd.creation_flags(CREATE_NO_WINDOW | extra);
    Some(cmd)
}

/// Input options that go before every `-i`: only plain files, and only the media formats
/// SuiCap writes. A text file named `.mp4` that is really a concat or HLS playlist is refused
/// instead of making ffmpeg open whatever the playlist names.
pub const INPUT_GUARD: [&str; 4] = [
    "-protocol_whitelist",
    "file",
    "-format_whitelist",
    "mov,mp4,m4a,matroska,webm",
];

/// Runs `cmd` to the end, collecting its output, and kills it when `limit` passes.
pub fn output_with_timeout(cmd: &mut Command, limit: Duration) -> std::io::Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            // The reader threads end on their own once the pipes close.
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "ffmpeg took too long and was stopped",
            ));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    Ok(Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_dir_requires_a_real_file() {
        let d = std::env::temp_dir().join(format!("suicap-tools-{}", std::process::id()));
        std::fs::create_dir_all(d.join(EXE)).unwrap(); // a directory named ffmpeg.exe
        assert!(in_dir(&d).is_none());
        std::fs::remove_dir(d.join(EXE)).unwrap();
        std::fs::write(d.join(EXE), b"x").unwrap();
        assert_eq!(in_dir(&d), Some(d.join(EXE)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[ignore]
    fn vendored_ffmpeg_is_found_in_debug_builds() {
        assert!(ffmpeg_path().is_some());
        assert!(command().is_some());
    }

    #[test]
    fn a_slow_child_is_killed_at_the_limit() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "ping -n 20 127.0.0.1 > nul"]);
        let t = Instant::now();
        let e = output_with_timeout(&mut cmd, Duration::from_millis(300)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(5));
        let mut quick = Command::new("cmd");
        quick.args(["/C", "echo hi"]);
        let o = output_with_timeout(&mut quick, Duration::from_secs(10)).unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("hi"));
    }
}
