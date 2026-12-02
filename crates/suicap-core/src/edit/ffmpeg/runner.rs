//! Runs `ffmpeg.exe` for an export: progress from `-progress pipe:1`, cancel by kill, long
//! filter graphs spilled to a script file, and the end of stderr as the error text.
//! The process runs at below-normal priority so capture never loses frames.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::Serialize;

use super::super::tools;

const STDERR_TAIL_LINES: usize = 40;
/// A filter graph longer than this is read from a file (`-/filter_complex`), so a long
/// sequence never runs into the Windows command-line length limit.
pub const MAX_INLINE_FILTER_CHARS: usize = 8000;
/// The command line may not be longer than this (Windows allows 32767).
pub const MAX_ARGV_CHARS: usize = 30_000;
pub const TOO_MANY_PIECES: &str = "Too many pieces for one exact export. Join fewer pieces or use Fast.";

/// Characters on the command line, counting a separator after each argument.
pub fn argv_len(args: &[String]) -> usize {
    args.iter().map(|a| a.chars().count() + 1).sum()
}

/// Folder for the filter script: SuiCap's own temp folder when it is set.
fn script_dir() -> PathBuf {
    crate::mux::temp_dir().unwrap_or_else(std::env::temp_dir)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub percent: f64,
    pub time_s: f64,
    pub speed: String,
}

/// Turns ffmpeg's `key=value` progress lines into updates.
pub struct ProgressTracker {
    duration: f64,
    seconds: Option<f64>,
    speed: String,
}

impl ProgressTracker {
    pub fn new(duration: f64) -> Self {
        Self {
            duration: duration.max(0.1),
            seconds: None,
            speed: "N/A".into(),
        }
    }

    /// Feed one line; returns an update when ffmpeg closes a progress block.
    pub fn feed(&mut self, line: &str) -> Option<Progress> {
        let (key, value) = line.trim().split_once('=')?;
        match key {
            "out_time_us" | "out_time_ms" => {
                // "N/A" or negative values appear before the first frame is written.
                self.seconds = value
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .filter(|us| *us >= 0)
                    .map(|us| us as f64 / 1e6);
                None
            }
            "speed" => {
                self.speed = value.trim().to_string();
                None
            }
            "progress" => {
                let seconds = self.seconds?;
                Some(Progress {
                    percent: (seconds / self.duration * 100.0).min(100.0),
                    time_s: seconds,
                    speed: self.speed.clone(),
                })
            }
            _ => None,
        }
    }
}

/// Cancel handle for one export job (lossless or exact).
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl Control {
    /// The flag the native join polls.
    pub fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Stops the job: sets the flag and kills a running `ffmpeg.exe`.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = child.kill();
        }
    }
}

/// Moves a long `-filter_complex` value into a file read with `-/filter_complex`. Returns the new arguments and
/// the script path to delete afterwards.
pub fn spill_long_filter(mut args: Vec<String>) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let Some(pos) = args.iter().position(|a| a == "-filter_complex") else {
        return Ok((args, None));
    };
    if args[pos + 1].len() <= MAX_INLINE_FILTER_CHARS {
        return Ok((args, None));
    }
    let dir = script_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not write the filter script: {e}"))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut n = 0u32;
    let path = loop {
        let candidate = dir.join(format!("suicap-filter-{}-{nanos}-{n}.txt", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(args[pos + 1].as_bytes())
                    .map_err(|e| format!("Could not write the filter script: {e}"))?;
                break candidate;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(format!("Could not write the filter script: {e}")),
        }
    };
    args[pos] = "-/filter_complex".into();
    args[pos + 1] = path.to_string_lossy().into_owned();
    Ok((args, Some(path)))
}

/// Removes the filter script on every exit path.
struct ScriptGuard(Option<PathBuf>);

impl Drop for ScriptGuard {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunError {
    Cancelled,
    Failed(String),
}

/// The meaningful end of ffmpeg's stderr.
fn error_text(tail: &VecDeque<String>) -> String {
    let lines: Vec<&str> = tail.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        "ffmpeg stopped without saying why.".into()
    } else {
        lines.join("\n")
    }
}

/// Runs ffmpeg with `args` (after the standard progress options) and blocks until it ends.
/// `duration_s` is the length of the finished file, for the percentage.
pub fn run(
    args: Vec<String>,
    duration_s: f64,
    control: &Control,
    on_progress: &dyn Fn(Progress),
) -> Result<(), RunError> {
    if control.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let (args, script) = spill_long_filter(args).map_err(RunError::Failed)?;
    let _guard = ScriptGuard(script);
    if argv_len(&args) > MAX_ARGV_CHARS {
        return Err(RunError::Failed(TOO_MANY_PIECES.into()));
    }
    let mut cmd = tools::command_with_flags(tools::BELOW_NORMAL_PRIORITY_CLASS)
        .ok_or_else(|| RunError::Failed("ffmpeg.exe was not found next to the app.".into()))?;
    cmd.args(["-hide_banner", "-nostdin", "-nostats", "-progress", "pipe:1"])
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| RunError::Failed(format!("Could not start ffmpeg: {e}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *control.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    if control.is_cancelled() {
        // A cancel that arrived between the check above and the spawn.
        control.cancel();
    }

    std::thread::scope(|scope| {
        // Keep the last stderr lines for the error text and drain the pipe so ffmpeg never blocks.
        let tail = scope.spawn(move || {
            let mut tail = VecDeque::<String>::new();
            if let Some(stderr) = stderr {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if tail.len() == STDERR_TAIL_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
            }
            tail
        });
        let mut tracker = ProgressTracker::new(duration_s);
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(p) = tracker.feed(&line) {
                    on_progress(p);
                }
            }
        }
        let tail = tail.join().unwrap_or_default();
        // Both pipes are closed, so the process is ending or already gone.
        let status = loop {
            let mut slot = control.child.lock().unwrap_or_else(|e| e.into_inner());
            let Some(child) = slot.as_mut() else { break None };
            match child.try_wait() {
                Ok(Some(s)) => break Some(Ok(s)),
                Ok(None) => {}
                Err(e) => break Some(Err(e)),
            }
            drop(slot);
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        *control.child.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if control.is_cancelled() {
            return Err(RunError::Cancelled);
        }
        match status {
            Some(Ok(s)) if s.success() => Ok(()),
            Some(Err(e)) => Err(RunError::Failed(format!("Could not wait for ffmpeg: {e}"))),
            _ => Err(RunError::Failed(error_text(&tail))),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_block(t: &mut ProgressTracker, us: &str, speed: &str) -> Option<Progress> {
        t.feed(&format!("out_time_us={us}"));
        t.feed(&format!("speed={speed}"));
        t.feed("progress=continue")
    }

    #[test]
    fn short_filter_graphs_stay_on_the_command_line() {
        let args = vec!["-i".to_string(), "a".into(), "-filter_complex".into(), "x".repeat(100)];
        let (out, script) = spill_long_filter(args.clone()).unwrap();
        assert_eq!(out, args);
        assert!(script.is_none());
    }

    #[test]
    fn long_filter_graphs_move_into_a_script_file() {
        let graph = "y".repeat(MAX_INLINE_FILTER_CHARS + 1);
        let args = vec![
            "-filter_complex".to_string(),
            graph.clone(),
            "-map".into(),
            "[v]".into(),
        ];
        let (out, script) = spill_long_filter(args).unwrap();
        let path = script.expect("script written");
        assert_eq!(out[0], "-/filter_complex");
        assert_eq!(out[1], path.to_string_lossy());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), graph);
        drop(ScriptGuard(Some(path.clone())));
        assert!(!path.exists());
    }

    #[test]
    fn a_huge_command_line_is_refused_before_ffmpeg_starts() {
        let args: Vec<String> = (0..600).map(|_| "x".repeat(60)).collect();
        assert!(argv_len(&args) > MAX_ARGV_CHARS);
        let c = Control::default();
        assert_eq!(
            run(args, 1.0, &c, &|_| {}),
            Err(RunError::Failed(TOO_MANY_PIECES.into()))
        );
    }

    #[test]
    fn args_without_a_filter_graph_pass_through() {
        let args = vec!["-i".to_string(), "a".into()];
        assert_eq!(spill_long_filter(args.clone()).unwrap().0, args);
    }

    #[test]
    fn reports_percent_time_and_speed() {
        let mut t = ProgressTracker::new(10.0);
        let p = feed_block(&mut t, "5000000", "1.5x").unwrap();
        assert_eq!(
            p,
            Progress {
                percent: 50.0,
                time_s: 5.0,
                speed: "1.5x".into()
            }
        );
    }

    #[test]
    fn percent_is_capped_at_one_hundred() {
        let mut t = ProgressTracker::new(1.0);
        assert_eq!(feed_block(&mut t, "9000000", "1x").unwrap().percent, 100.0);
    }

    #[test]
    fn ignores_blocks_before_the_first_frame() {
        let mut t = ProgressTracker::new(10.0);
        assert!(feed_block(&mut t, "N/A", "N/A").is_none());
        assert!(feed_block(&mut t, "-9223372036854775808", "N/A").is_none());
    }

    #[test]
    fn unknown_speed_stays_na_and_noise_is_ignored() {
        let mut t = ProgressTracker::new(10.0);
        assert!(t.feed("frame=12").is_none());
        assert!(t.feed("not a key value line").is_none());
        assert_eq!(feed_block(&mut t, "1000000", "N/A").unwrap().speed, "N/A");
    }

    #[test]
    fn error_text_is_the_non_empty_tail() {
        let tail: VecDeque<String> = ["", "  a  ", "b", ""].map(String::from).into();
        assert_eq!(error_text(&tail), "a\nb");
        assert!(error_text(&VecDeque::new()).contains("without saying why"));
    }

    #[test]
    fn a_cancelled_control_never_starts_ffmpeg() {
        let c = Control::default();
        c.cancel();
        assert_eq!(run(vec![], 1.0, &c, &|_| {}), Err(RunError::Cancelled));
    }
}
