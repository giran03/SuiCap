// Waveform data for the overview bar and the audio lanes: one cached RMS curve per source and audio
// position. Tracks may be fetched side by side; the backend limits how many decode at once.
import { api } from "../api";
import { clamp } from "./time";

export const WAVE_MIN_BUCKETS = 100;
export const WAVE_MAX_BUCKETS = 4000;
const BUCKETS_PER_SECOND = 2;

export const bucketsFor = (durationSeconds: number) =>
  clamp(Math.ceil(durationSeconds * BUCKETS_PER_SECOND), WAVE_MIN_BUCKETS, WAVE_MAX_BUCKETS);

/**
 * `bars` loudness values for the source slice [inSec, outSec] of a curve that spans `duration`
 * seconds: each bar is the loudest bucket it covers, so short peaks survive shrinking.
 */
export function sliceWave(wave: number[], duration: number, inSec: number, outSec: number, bars: number): number[] {
  if (!wave.length || !(duration > 0) || bars < 1 || !(outSec > inSec)) return Array(Math.max(0, Math.floor(bars))).fill(0);
  const n = wave.length;
  const per = n / duration;
  const out: number[] = [];
  for (let b = 0; b < bars; b++) {
    const t0 = inSec + ((outSec - inSec) * b) / bars;
    const t1 = inSec + ((outSec - inSec) * (b + 1)) / bars;
    const i0 = clamp(Math.floor(t0 * per), 0, n - 1);
    const i1 = clamp(Math.max(i0, Math.ceil(t1 * per) - 1), 0, n - 1);
    let peak = 0;
    for (let i = i0; i <= i1; i++) if (wave[i] > peak) peak = wave[i];
    out.push(clamp(peak, 0, 1));
  }
  return out;
}

const cache = new Map<string, Promise<number[] | null>>();

export const waveKey = (path: string, position: number) => `${path}|${position}`;

/** The loudness curve of one audio track of a source, or null when it cannot be decoded. Cached. */
export function loadWaveform(path: string, durationSeconds: number, position: number): Promise<number[] | null> {
  const key = waveKey(path, position);
  let hit = cache.get(key);
  if (!hit) {
    hit = api.editWaveform(path, position, bucketsFor(durationSeconds)).catch(() => null);
    cache.set(key, hit);
  }
  return hit;
}
