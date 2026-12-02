// Pure helpers for the live audio preview (ported from Clipper's audioMix.ts, without fades).
import type { TrackEdit } from "../api";
import { clamp } from "./time";

export type MixTrack = { mute: boolean; volume: number };

export const MIN_VOLUME = 0;
export const MAX_VOLUME = 200;
export const DEFAULT_VOLUME = 100;

/** Linear gain for one track. Volume is a percentage and may go above 100. */
export function trackGain(track: MixTrack): number {
  return track.mute ? 0 : clamp(track.volume, MIN_VOLUME, MAX_VOLUME) / 100;
}

/** How far an audio element may drift from the video before it is pulled back, in seconds. */
export const MAX_DRIFT_SECONDS = 0.12;
export const needsResync = (audioTime: number, videoTime: number) => Math.abs(audioTime - videoTime) > MAX_DRIFT_SECONDS;

const METER_FLOOR_DB = -60;

/** RMS (0..1, linear) as a 0..1 meter position on a dB scale, silence below -60 dB. */
export function meterLevel(rms: number): number {
  if (!(rms > 0)) return 0;
  return clamp((20 * Math.log10(rms) - METER_FLOOR_DB) / -METER_FLOOR_DB, 0, 1);
}

/** The per-position track edits for a project with `count` audio positions: keeps what exists, adds defaults. */
export function fitTracks(existing: TrackEdit[], count: number): TrackEdit[] {
  const out: TrackEdit[] = [];
  for (let position = 0; position < count; position++) {
    const old = existing.find((t) => t.position === position);
    out.push({ position, mute: old?.mute ?? false, volume: clamp(old?.volume ?? DEFAULT_VOLUME, MIN_VOLUME, MAX_VOLUME) });
  }
  return out;
}

/** Saved track data back into edits: drops malformed entries, clamps volume. */
export function sanitizeTracks(raw: unknown): TrackEdit[] {
  if (!Array.isArray(raw)) return [];
  const out: TrackEdit[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const t = item as Record<string, unknown>;
    if (typeof t.position !== "number" || !Number.isInteger(t.position) || t.position < 0 || t.position > 63) continue;
    if (out.some((o) => o.position === t.position)) continue;
    const volume = typeof t.volume === "number" && Number.isFinite(t.volume) ? t.volume : DEFAULT_VOLUME;
    out.push({ position: t.position, mute: t.mute === true, volume: clamp(Math.round(volume), MIN_VOLUME, MAX_VOLUME) });
  }
  return out.sort((a, b) => a.position - b.position);
}

/** True when any track is changed from its default: a lossless copy cannot apply volume. */
export const hasVolumeChange = (tracks: TrackEdit[]) => tracks.some((t) => !t.mute && t.volume !== DEFAULT_VOLUME);
