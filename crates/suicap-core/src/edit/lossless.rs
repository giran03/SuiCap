//! Native multi-piece stream-copy join (a generalised `mux::trim`).
//!
//! Each piece starts at the video keyframe at or before its start. Timestamps are rebased
//! so piece k continues where piece k-1 ended, with strictly increasing dts per stream.
//! Only the video stream and the unmuted audio positions are written, with their metadata
//! (track titles). Output goes to `<name>.tmp` and replaces the target when complete.

use std::{
    ffi::{CStr, CString},
    path::{Path, PathBuf},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use ffmpeg_sys_next as ffi;

use super::model::TrackEdit;
use crate::mux::{self, AvPacket, InFormat, OutFormat, check, replace_file, temp_path};

/// The error text of a join stopped through the cancel flag.
pub const CANCELLED: &str = "cancelled";

const US: ffi::AVRational = ffi::AVRational { num: 1, den: 1_000_000 };
/// Packets held while looking for the start keyframe may not exceed this.
const MAX_HELD_BYTES: usize = 256 << 20;

#[derive(Debug, Clone)]
pub struct JoinInfo {
    /// Length of the written file, microseconds.
    pub duration_us: i64,
    /// Where each piece really starts in its source (the keyframe at or before the In).
    pub piece_starts_us: Vec<i64>,
}

pub(crate) fn path_c(p: &Path) -> Result<CString, String> {
    p.to_str()
        .and_then(|s| CString::new(s).ok())
        .ok_or_else(|| format!("unsupported path {}", p.display()))
}

fn err(e: mux::MuxError) -> String {
    e.to_string()
}

/// A new output context for `fmt_name` writing `tmp`. The guard removes `tmp` unless
/// `finished` is set.
pub(crate) fn alloc_out(fmt_name: &CStr, tmp: &Path, ctmp: &CStr) -> Result<OutFormat, String> {
    // SAFETY: `fmt_name` and `ctmp` are valid C strings; the context is owned by the guard.
    unsafe {
        let mut out_ptr = ptr::null_mut();
        check(
            "avformat_alloc_output_context2",
            ffi::avformat_alloc_output_context2(&mut out_ptr, ptr::null(), fmt_name.as_ptr(), ctmp.as_ptr()),
        )
        .map_err(err)?;
        Ok(OutFormat {
            fmt: out_ptr,
            tmp: tmp.to_path_buf(),
            finished: false,
        })
    }
}

/// Copies the title between the "title" and "handler_name" tags, so a name written by an
/// MP4 source survives in MKV and the other way round.
///
/// # Safety
/// `st` must be a valid stream owned by an output context.
unsafe fn mirror_title(st: *mut ffi::AVStream) {
    // SAFETY: caller guarantees `st`; dictionary calls take the stream's own dictionary.
    unsafe {
        let get = |key: &CStr| {
            let e = ffi::av_dict_get((*st).metadata, key.as_ptr(), ptr::null(), 0);
            (!e.is_null() && *(*e).value != 0).then(|| (*e).value)
        };
        match (get(c"title"), get(c"handler_name")) {
            (Some(t), None) => {
                let v = CStr::from_ptr(t).to_owned();
                ffi::av_dict_set(&mut (*st).metadata, c"handler_name".as_ptr(), v.as_ptr(), 0);
            }
            (None, Some(h)) => {
                let v = CStr::from_ptr(h).to_owned();
                ffi::av_dict_set(&mut (*st).metadata, c"title".as_ptr(), v.as_ptr(), 0);
            }
            _ => {}
        }
    }
}

/// Adds an output stream that copies `in_st` (parameters, rates, disposition, metadata).
///
/// # Safety
/// `out` must hold a live context that has not written its header, and `in_st` a valid stream.
pub(crate) unsafe fn add_copy_stream(out: &OutFormat, in_st: *mut ffi::AVStream, hvc1: bool) -> Result<(), String> {
    // SAFETY: per the function contract; the new stream is owned by the output context.
    unsafe {
        let st = ffi::avformat_new_stream(out.fmt, ptr::null());
        if st.is_null() {
            return Err("avformat_new_stream returned NULL".into());
        }
        check(
            "avcodec_parameters_copy",
            ffi::avcodec_parameters_copy((*st).codecpar, (*in_st).codecpar),
        )
        .map_err(err)?;
        (*(*st).codecpar).codec_tag = if hvc1 && (*(*st).codecpar).codec_id == ffi::AVCodecID::AV_CODEC_ID_HEVC {
            u32::from_le_bytes(*b"hvc1")
        } else {
            0
        };
        (*st).time_base = (*in_st).time_base;
        (*st).avg_frame_rate = (*in_st).avg_frame_rate;
        (*st).disposition = (*in_st).disposition;
        ffi::av_dict_copy(&mut (*st).metadata, (*in_st).metadata, 0);
        if (*(*st).codecpar).codec_type == ffi::AVMediaType::AVMEDIA_TYPE_AUDIO {
            mirror_title(st);
        }
        Ok(())
    }
}

/// Opens the output file and writes the header (`+faststart` for MP4-family muxers).
///
/// # Safety
/// `out` must hold a live context with all streams added and no header written yet.
pub(crate) unsafe fn start_output(out: &OutFormat, ctmp: &CStr, faststart: bool) -> Result<(), String> {
    // SAFETY: per the function contract; the options dictionary is freed before returning.
    unsafe {
        if (*(*out.fmt).oformat).flags & ffi::AVFMT_NOFILE == 0 {
            check(
                "avio_open",
                ffi::avio_open(&mut (*out.fmt).pb, ctmp.as_ptr(), ffi::AVIO_FLAG_WRITE),
            )
            .map_err(err)?;
        }
        let mut opts: *mut ffi::AVDictionary = ptr::null_mut();
        if faststart {
            ffi::av_dict_set(&mut opts, c"movflags".as_ptr(), c"+faststart".as_ptr(), 0);
        }
        let ret = ffi::avformat_write_header(out.fmt, &mut opts);
        ffi::av_dict_free(&mut opts);
        check("avformat_write_header", ret).map(|_| ()).map_err(err)
    }
}

pub(crate) fn new_packet() -> Result<AvPacket, String> {
    // SAFETY: allocates a packet owned by the guard.
    let p = unsafe { ffi::av_packet_alloc() };
    if p.is_null() {
        Err("av_packet_alloc returned NULL".into())
    } else {
        Ok(AvPacket(p))
    }
}

/// Which input stream goes to which output stream for one piece.
struct Mapping {
    /// Indexed by input stream: the output stream, or `None` when it is not copied.
    out_of: Vec<Option<usize>>,
    video: usize,
}

/// Maps the first picture stream to output 0 and each kept audio position to the next
/// outputs, in position order. `kept` says whether an audio position is written.
///
/// # Safety
/// `ctx` must be an open, stream-probed input.
unsafe fn map_streams(ctx: &InFormat, kept: &dyn Fn(usize) -> bool) -> Result<Mapping, String> {
    // SAFETY: per the function contract; only stream parameters are read.
    unsafe {
        let nb = (*ctx.0).nb_streams as usize;
        let mut out_of = vec![None; nb];
        let mut video = None;
        let mut position = 0usize;
        let mut next_audio = 1usize;
        for (i, slot) in out_of.iter_mut().enumerate() {
            let st = &**(*ctx.0).streams.add(i);
            match (*st.codecpar).codec_type {
                ffi::AVMediaType::AVMEDIA_TYPE_VIDEO
                    if video.is_none() && st.disposition & ffi::AV_DISPOSITION_ATTACHED_PIC == 0 =>
                {
                    video = Some(i);
                    *slot = Some(0);
                }
                ffi::AVMediaType::AVMEDIA_TYPE_AUDIO => {
                    if kept(position) {
                        *slot = Some(next_audio);
                        next_audio += 1;
                    }
                    position += 1;
                }
                _ => {}
            }
        }
        let video = video.ok_or_else(|| "the file has no video".to_string())?;
        Ok(Mapping { out_of, video })
    }
}

fn open_input(path: &Path) -> Result<InFormat, String> {
    super::open(path)
}

/// Timeline carried from piece to piece.
struct Timeline {
    /// Last dts written per output stream, in that stream's time base.
    last_dts: Vec<i64>,
    /// End of everything written so far, microseconds.
    end_us: i64,
}

fn stamp_of(p: *const ffi::AVPacket) -> i64 {
    // SAFETY: callers pass a live packet.
    unsafe {
        if (*p).pts != ffi::AV_NOPTS_VALUE {
            (*p).pts
        } else {
            (*p).dts
        }
    }
}

/// Copies one piece. Returns the source time its first packet sits at.
///
/// # Safety
/// `inp` must be an open input, `out` an output with its header written, and `map` built
/// from `inp`.
#[allow(clippy::too_many_arguments)]
unsafe fn copy_piece(
    inp: &InFormat,
    out: &OutFormat,
    map: &Mapping,
    (start_us, end_us): (i64, i64),
    offset_us: i64,
    tl: &mut Timeline,
    cancel: &AtomicBool,
    report: &mut dyn FnMut(f64),
) -> Result<i64, String> {
    // SAFETY: per the function contract. Every packet is owned by an `AvPacket` guard or by
    // the muxer once written; stream pointers belong to the two contexts, which outlive this call.
    unsafe {
        // Jump to the keyframe at or before the start; a file without an index reads from 0.
        let _ = ffi::av_seek_frame(inp.0, -1, start_us.max(0), ffi::AVSEEK_FLAG_BACKWARD);
        let pkt = new_packet()?;
        let in_tb = |idx: usize| (**(*inp.0).streams.add(idx)).time_base;
        let mut base: Option<i64> = None;
        let mut held: Vec<AvPacket> = Vec::new();
        let mut held_bytes = 0usize;

        // Writes one packet at the new position. `Ok(true)` = the piece is over.
        let mut emit = |p: *mut ffi::AVPacket, base: i64, tl: &mut Timeline| -> Result<bool, String> {
            let idx = (*p).stream_index as usize;
            let Some(out_idx) = map.out_of.get(idx).copied().flatten() else {
                return Ok(false);
            };
            let tb = in_tb(idx);
            let ts_us = ffi::av_rescale_q(stamp_of(p), tb, US);
            if idx == map.video {
                // Decode order: stop once a frame is decoded past the end. Later frames cannot
                // be needed, and earlier-decoded ones may still show a little after the end.
                let dts = if (*p).dts != ffi::AV_NOPTS_VALUE {
                    (*p).dts
                } else {
                    stamp_of(p)
                };
                if ffi::av_rescale_q(dts, tb, US) > end_us {
                    return Ok(true);
                }
            } else if ts_us > end_us {
                return Ok(false);
            }
            if ts_us < base {
                return Ok(false);
            }
            let out_stream = *(*out.fmt).streams.add(out_idx);
            let out_tb = (*out_stream).time_base;
            ffi::av_packet_rescale_ts(p, tb, out_tb);
            let delta = ffi::av_rescale_q(offset_us - base, US, out_tb);
            if (*p).pts != ffi::AV_NOPTS_VALUE {
                (*p).pts = (*p).pts.saturating_add(delta);
            }
            if (*p).dts != ffi::AV_NOPTS_VALUE {
                (*p).dts = (*p).dts.saturating_add(delta);
            }
            // Strictly increasing dts per stream, also across the seam between pieces.
            let last = tl.last_dts[out_idx];
            let cur = if (*p).dts != ffi::AV_NOPTS_VALUE {
                (*p).dts
            } else {
                (*p).pts
            };
            if last != i64::MIN && cur <= last {
                let fixed = last + 1;
                if (*p).dts != ffi::AV_NOPTS_VALUE {
                    (*p).dts = fixed;
                }
                if (*p).pts == ffi::AV_NOPTS_VALUE || (*p).pts < fixed {
                    (*p).pts = fixed;
                }
            }
            if (*p).pts != ffi::AV_NOPTS_VALUE && (*p).dts != ffi::AV_NOPTS_VALUE && (*p).pts < (*p).dts {
                (*p).pts = (*p).dts;
            }
            tl.last_dts[out_idx] = if (*p).dts != ffi::AV_NOPTS_VALUE {
                (*p).dts
            } else {
                (*p).pts
            };
            let dur = if (*p).duration > 0 {
                (*p).duration
            } else if idx == map.video {
                let r = (**(*inp.0).streams.add(idx)).avg_frame_rate;
                if r.num > 0 && r.den > 0 {
                    ffi::av_rescale_q(1, ffi::AVRational { num: r.den, den: r.num }, out_tb)
                } else {
                    0
                }
            } else {
                0
            };
            let end = stamp_of(p).saturating_add(dur);
            tl.end_us = tl.end_us.max(ffi::av_rescale_q(end, out_tb, US));
            (*p).pos = -1;
            (*p).stream_index = out_idx as i32;
            let span = (end_us - base).max(1) as f64;
            report(((ts_us - base) as f64 / span).clamp(0.0, 1.0));
            check(
                "av_interleaved_write_frame",
                ffi::av_interleaved_write_frame(out.fmt, p),
            )
            .map_err(err)?;
            Ok(false)
        };

        'read: loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            let ret = ffi::av_read_frame(inp.0, pkt.0);
            let eof = ret == ffi::AVERROR_EOF;
            if !eof {
                check("av_read_frame", ret).map_err(err)?;
            }
            if eof {
                // Short file: begin at the held keyframe if nothing came after the start.
                if base.is_none() && !held.is_empty() {
                    let first = held[0].0;
                    let b = ffi::av_rescale_q(stamp_of(first), in_tb((*first).stream_index as usize), US);
                    base = Some(b);
                    for h in held.drain(..) {
                        if emit(h.0, b, tl)? {
                            break;
                        }
                    }
                }
                break 'read;
            }
            let idx = (*pkt.0).stream_index as usize;
            if map.out_of.get(idx).copied().flatten().is_none() || stamp_of(pkt.0) == ffi::AV_NOPTS_VALUE {
                ffi::av_packet_unref(pkt.0);
                continue;
            }
            let is_video = idx == map.video;
            let is_key = (*pkt.0).flags & ffi::AV_PKT_FLAG_KEY != 0;
            let ts_us = ffi::av_rescale_q(stamp_of(pkt.0), in_tb(idx), US);

            if base.is_none() {
                if !is_video {
                    // Audio only matters once a start keyframe is held; what comes before is cut.
                    if !held.is_empty() {
                        held_bytes += (*pkt.0).size.max(0) as usize;
                        if held_bytes > MAX_HELD_BYTES {
                            return Err("the clip has too few keyframes to cut here".into());
                        }
                        let copy = ffi::av_packet_clone(pkt.0);
                        if !copy.is_null() {
                            held.push(AvPacket(copy));
                        }
                    }
                    ffi::av_packet_unref(pkt.0);
                    continue;
                }
                if ts_us <= start_us {
                    // Still before the start: remember the latest keyframe and what follows it.
                    if is_key {
                        held.clear();
                        held_bytes = 0;
                    }
                    if is_key || !held.is_empty() {
                        held_bytes += (*pkt.0).size.max(0) as usize;
                        if held_bytes > MAX_HELD_BYTES {
                            return Err("the clip has too few keyframes to cut here".into());
                        }
                        let copy = ffi::av_packet_clone(pkt.0);
                        if !copy.is_null() {
                            held.push(AvPacket(copy));
                        }
                    }
                    ffi::av_packet_unref(pkt.0);
                    continue;
                }
                // First video packet past the start.
                if held.is_empty() {
                    if !is_key {
                        ffi::av_packet_unref(pkt.0);
                        continue; // wait for a keyframe
                    }
                    base = Some(ts_us);
                } else {
                    let first = held[0].0;
                    let b = ffi::av_rescale_q(stamp_of(first), in_tb((*first).stream_index as usize), US);
                    base = Some(b);
                    for h in held.drain(..) {
                        if emit(h.0, b, tl)? {
                            break 'read;
                        }
                    }
                }
            }
            let b = base.unwrap_or(0);
            let over = emit(pkt.0, b, tl)?;
            ffi::av_packet_unref(pkt.0);
            if over {
                break 'read;
            }
        }
        base.ok_or_else(|| "no video in the chosen range".to_string())
    }
}

/// Joins `[start_us, end_us]` ranges of several sources into `output` (`.mp4` or `.mkv`)
/// without re-encoding. `pieces` come in output order; every source must have the stream
/// layout of the first (see `edit::compat`). Audio positions muted in `tracks` are left out.
/// `progress` gets 0..1 as the join advances; `cancel` stops it with [`CANCELLED`].
pub fn join(
    pieces: &[(PathBuf, i64, i64)],
    tracks: &[TrackEdit],
    output: &Path,
    progress: &dyn Fn(f64),
    cancel: &AtomicBool,
) -> Result<JoinInfo, String> {
    let first = pieces.first().ok_or_else(|| "no pieces to join".to_string())?;
    let is_mp4 = output.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    let fmt_name: &CStr = if is_mp4 { c"mp4" } else { c"matroska" };
    let tmp = temp_path(output).map_err(|e| e.to_string())?;
    let ctmp = path_c(&tmp)?;
    let kept = |position: usize| !tracks.iter().any(|t| t.position == position && t.mute);

    let mut out = alloc_out(fmt_name, &tmp, &ctmp)?;
    // SAFETY: libavformat stream copy. Input contexts, packets and the output context are
    // all RAII guards, and the `.tmp` file is removed by `OutFormat` unless `finished` is set.
    unsafe {
        {
            let inp = open_input(&first.0)?;
            let map = map_streams(&inp, &kept)?;
            let mut order: Vec<(usize, usize)> = map
                .out_of
                .iter()
                .enumerate()
                .filter_map(|(i, o)| o.map(|o| (o, i)))
                .collect();
            order.sort_unstable();
            for (_, in_idx) in order {
                add_copy_stream(&out, *(*inp.0).streams.add(in_idx), is_mp4)?;
            }
            start_output(&out, &ctmp, is_mp4)?;
        }
        let out_streams = (*out.fmt).nb_streams as usize;
        let mut tl = Timeline {
            last_dts: vec![i64::MIN; out_streams],
            end_us: 0,
        };
        let n = pieces.len() as f64;
        let mut starts = Vec::with_capacity(pieces.len());
        let mut last_report = -1.0f64;
        for (k, (path, start_us, end_us)) in pieces.iter().enumerate() {
            let inp = open_input(path)?;
            let map = map_streams(&inp, &kept)?;
            if map.out_of.iter().flatten().any(|&o| o >= out_streams) {
                return Err(format!(
                    "Piece {} has more audio tracks than the first piece, so it cannot be joined without re-encoding.",
                    k + 1
                ));
            }
            let offset = tl.end_us;
            let mut report = |frac: f64| {
                let total = (k as f64 + frac) / n;
                if total - last_report >= 0.002 {
                    last_report = total;
                    progress(total);
                }
            };
            let base = copy_piece(
                &inp,
                &out,
                &map,
                (*start_us, (*end_us).max(*start_us)),
                offset,
                &mut tl,
                cancel,
                &mut report,
            )
            .map_err(|e| {
                if e == CANCELLED || pieces.len() == 1 {
                    e
                } else {
                    format!("Piece {}: {e}", k + 1)
                }
            })?;
            starts.push(base);
        }
        check("av_write_trailer", ffi::av_write_trailer(out.fmt)).map_err(err)?;
        out.close();
        replace_file(&tmp, output).map_err(|e| e.to_string())?;
        out.finished = true;
        progress(1.0);
        Ok(JoinInfo {
            duration_us: tl.end_us,
            piece_starts_us: starts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{probe, testutil::make_clip, tools};

    fn read_packets(path: &Path) -> Vec<(usize, i64, i64)> {
        let ctx = open_input(path).unwrap();
        let mut out = Vec::new();
        // SAFETY: test-only read loop over an open input guarded by `ctx`.
        unsafe {
            let pkt = new_packet().unwrap();
            while ffi::av_read_frame(ctx.0, pkt.0) >= 0 {
                let i = (*pkt.0).stream_index as usize;
                let tb = (**(*ctx.0).streams.add(i)).time_base;
                out.push((
                    i,
                    ffi::av_rescale_q((*pkt.0).dts, tb, US),
                    ffi::av_rescale_q((*pkt.0).pts, tb, US),
                ));
                ffi::av_packet_unref(pkt.0);
            }
        }
        out
    }

    #[test]
    fn empty_piece_list_and_missing_files_fail_cleanly() {
        let cancel = AtomicBool::new(false);
        let out = std::env::temp_dir().join(format!("suicap-join-none-{}.mp4", std::process::id()));
        assert!(join(&[], &[], &out, &|_| {}, &cancel).is_err());
        let r = join(
            &[(PathBuf::from("Z:/nope.mp4"), 0, 1_000_000)],
            &[],
            &out,
            &|_| {},
            &cancel,
        );
        assert!(r.is_err());
        assert!(!out.exists());
        let mut tmp = out.as_os_str().to_owned();
        tmp.push(".tmp");
        assert!(!PathBuf::from(tmp).exists(), "no .tmp left behind");
    }

    /// Needs the vendored ffmpeg with its DLLs on PATH:
    /// `cargo test -p suicap-core lossless -- --ignored`.
    #[test]
    #[ignore]
    fn joins_three_pieces_from_two_files_without_reencoding() {
        for ext in ["mp4", "mkv"] {
            let a = make_clip(&format!("join-a-{ext}"), ext);
            let b = make_clip(&format!("join-b-{ext}"), ext);
            let out = a.with_file_name(format!("joined.{ext}"));
            let pieces = vec![
                (a.clone(), 500_000, 2_000_000), // starts mid-GOP: begins at the 0 s keyframe
                (b.clone(), 1_000_000, 2_500_000),
                (a.clone(), 2_000_000, 3_500_000),
            ];
            let cancel = AtomicBool::new(false);
            let last = std::cell::Cell::new(0.0f64);
            let info = join(&pieces, &[], &out, &|p| last.set(p), &cancel).unwrap();
            assert_eq!(last.get(), 1.0);
            assert_eq!(info.piece_starts_us.len(), 3);
            assert_eq!(info.piece_starts_us[0], 0, "snapped back to the keyframe");
            assert_eq!(info.piece_starts_us[1], 1_000_000);

            let got = probe::probe(&out).unwrap();
            eprintln!(
                "{ext}: wanted 4.5 s, got {:.3} s, piece starts {:?} us, {} audio, titles {:?}",
                got.duration,
                info.piece_starts_us,
                got.audio.len(),
                got.audio.iter().map(|a| a.title.as_str()).collect::<Vec<_>>()
            );
            // Wanted 1.5 + 1.5 + 1.5 = 4.5 s; every piece may start up to one GOP (1 s) early.
            let wanted = 4.5;
            assert!(
                got.duration >= wanted - 0.2 && got.duration <= wanted + 3.0 + 0.2,
                "{ext}: duration {}",
                got.duration
            );
            assert!((got.duration - info.duration_us as f64 / 1e6).abs() < 0.2);
            assert_eq!(got.audio.len(), 2, "both audio tracks kept");
            assert_eq!(got.audio[0].title, "Mix");
            assert_eq!(got.audio[1].title, "Mic");
            assert_eq!((got.width, got.height), (320, 240));

            let mut last_dts = std::collections::HashMap::<usize, i64>::new();
            for (stream, dts, _pts) in read_packets(&out) {
                if let Some(prev) = last_dts.insert(stream, dts) {
                    assert!(dts > prev, "{ext}: stream {stream} dts {dts} after {prev}");
                }
            }
            assert_eq!(last_dts.len(), 3);

            // Muting position 1 drops that audio stream.
            let muted = a.with_file_name(format!("muted.{ext}"));
            let mute = [TrackEdit {
                position: 0,
                mute: true,
                volume: 100,
            }];
            join(&pieces[..1], &mute, &muted, &|_| {}, &cancel).unwrap();
            let m = probe::probe(&muted).unwrap();
            assert_eq!(m.audio.len(), 1);
            assert_eq!(m.audio[0].title, "Mic");

            // A cancelled join leaves nothing behind.
            let stop = AtomicBool::new(true);
            let dead = a.with_file_name(format!("dead.{ext}"));
            assert_eq!(join(&pieces, &[], &dead, &|_| {}, &stop).unwrap_err(), CANCELLED);
            assert!(!dead.exists());
            for f in [a, b] {
                std::fs::remove_dir_all(f.parent().unwrap()).unwrap();
            }
        }
        assert!(tools::ffmpeg_path().is_some());
    }
}
