export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** 1:15:03.40 — hours are not zero padded, centiseconds always shown. */
export function formatTimecode(seconds: number, decimals = 2): string {
  const s = Math.max(0, seconds);
  const factor = 10 ** decimals;
  const total = Math.floor(s * factor + 1e-6);
  const frac = total % factor;
  const whole = Math.floor(total / factor);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const sec = whole % 60;
  const base = `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}`;
  return decimals > 0 ? `${base}.${String(frac).padStart(decimals, "0")}` : base;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "—";
  const gb = 1024 ** 3;
  const mb = 1024 ** 2;
  return bytes >= gb ? `${(bytes / gb).toFixed(2)} GB` : `${(bytes / mb).toFixed(bytes >= 100 * mb ? 0 : 1)} MB`;
}

export const frameToSeconds = (frame: number, fps: number) => frame / fps;
export const secondsToFrame = (seconds: number, fps: number) => Math.round(seconds * fps);

/**
 * Seek target for showing frame `n`. Aiming at the middle of the frame avoids the
 * browser landing on the previous frame through floating point rounding.
 */
export const seekTimeForFrame = (frame: number, fps: number) => (frame + 0.5) / fps;

const MIN_WINDOW_SECONDS = 10;
const FOLLOW_SPAN_SECONDS = 120;
const FOLLOW_RADIUS_SECONDS = 30;

/**
 * The slice of the recording the zoomed trim strip shows.
 * A short clip is framed with padding; a long selection (the whole file by default)
 * follows the playhead instead so the strip is always zoomed in enough to work with.
 */
export function stripWindow(inSec: number, outSec: number, playheadSec: number, duration: number): [number, number] {
  let start: number;
  let end: number;
  if (outSec - inSec > FOLLOW_SPAN_SECONDS) {
    start = playheadSec - FOLLOW_RADIUS_SECONDS;
    end = playheadSec + FOLLOW_RADIUS_SECONDS;
  } else {
    const pad = Math.max(5, (outSec - inSec) * 0.25);
    start = inSec - pad;
    end = outSec + pad;
  }
  if (end - start < MIN_WINDOW_SECONDS) {
    const mid = (start + end) / 2;
    start = mid - MIN_WINDOW_SECONDS / 2;
    end = mid + MIN_WINDOW_SECONDS / 2;
  }
  const span = Math.min(end - start, duration);
  start = clamp(start, 0, Math.max(0, duration - span));
  return [start, start + span];
}

/** Distance in seconds from the cut start back to the keyframe a fast cut would use. */
export function keyframeLeadIn(keyframes: number[], inSec: number): number {
  const before = keyframes.filter((k) => k <= inSec + 0.0005);
  if (!before.length) return 0;
  return Math.max(0, inSec - before[before.length - 1]);
}
