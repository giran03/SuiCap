// Export panel logic, kept apart from the component so it can be tested: when Fast is allowed, and
// how the project becomes an ExportRequest.
import type { Codec, EncoderInfo, ExportQuality, ExportRequest, PieceSpec, Resolution, TrackEdit } from "../api";
import { hasVolumeChange } from "./audioMix";
import { hasLaneEdits, levelsOf } from "./lanes";
import type { Piece } from "./pieces";

export type SizeChoice = "original" | "p1080" | "p720" | "p480";
export type AudioChoice = "separate" | "mixdown";

export interface ExportChoices {
  mode: "lossless" | "exact";
  codec: Codec;
  size: SizeChoice;
  quality: ExportQuality;
  audio: AudioChoice;
  container: "mp4" | "mkv";
  /** Size limit in MB; set by a "Under N MB" preset. */
  targetMb?: number | null;
}

/** A starting point for the export options. Every preset re-encodes into an MP4 with one mixed audio track. */
export interface ExportPreset {
  id: string;
  label: string;
  hint?: string;
  /** Fit under this many MB: the size and quality are then chosen for the clip's length. */
  targetMb?: number;
  size?: SizeChoice;
  quality?: ExportQuality;
}

export const CUSTOM_PRESET = "custom";

export const EXPORT_PRESETS: ExportPreset[] = [
  { id: CUSTOM_PRESET, label: "Custom" },
  { id: "mb20", label: "Under 20 MB", hint: "Discord, free accounts", targetMb: 20 },
  { id: "mb25", label: "Under 25 MB", hint: "Email and chat", targetMb: 25 },
  { id: "mb50", label: "Under 50 MB", hint: "Discord, Nitro Basic", targetMb: 50 },
  { id: "mb100", label: "Under 100 MB", hint: "Forums and shares", targetMb: 100 },
  { id: "share1080", label: "Share · 1080p", hint: "Good picture, moderate size", size: "p1080", quality: "standard" },
  { id: "small720", label: "Small · 720p", hint: "Quick to upload", size: "p720", quality: "small" },
  { id: "best", label: "Best quality", hint: "Original size, high bitrate", size: "original", quality: "high" },
];

export const toSpecs = (pieces: Piece[]): PieceSpec[] =>
  pieces.map((p) => {
    const audio = levelsOf(p);
    return { path: p.path, start_frame: p.inFrame, end_frame: p.outFrame, ...(audio.length && { audio }) };
  });

export const sizeOf = (s: SizeChoice): Resolution => ({ kind: s });

/**
 * Why a lossless (Fast) export is not available, or null when it is. The reasons are shown as they
 * are: a sentence the user can act on.
 */
export function fastBlockReason(args: { compat: { lossless: boolean; reason: string | null } | null; tracks: TrackEdit[]; audio: AudioChoice; pieces?: Piece[] }): string | null {
  if (args.compat && !args.compat.lossless) return args.compat.reason ?? "These pieces can't be joined without re-encoding.";
  if (args.audio === "mixdown") return "Mixing to one track needs a re-encode.";
  if (hasVolumeChange(args.tracks)) return "A changed track volume needs a re-encode.";
  if (hasLaneEdits(args.pieces ?? [], args.tracks)) return "Muted, deleted or re-levelled audio clips need a re-encode.";
  return null;
}

export function buildRequest(pieces: Piece[], tracks: TrackEdit[], c: ExportChoices): ExportRequest {
  return {
    pieces: toSpecs(pieces),
    mode: c.mode,
    container: c.container,
    codec: c.codec,
    size: sizeOf(c.size),
    quality: c.quality,
    audio: c.audio,
    tracks: tracks.map((t) => ({ position: t.position, mute: t.mute, volume: t.volume })),
    ...(c.targetMb ? { target_mb: c.targetMb } : {}),
  };
}

/** Codecs the machine can encode, in the order the backend lists them, without repeats. */
export function codecChoices(encoders: EncoderInfo[]): { codec: Codec; hardware: boolean; encoder: string }[] {
  const seen = new Set<Codec>();
  const out: { codec: Codec; hardware: boolean; encoder: string }[] = [];
  for (const e of encoders) {
    if (seen.has(e.codec)) continue;
    seen.add(e.codec);
    out.push({ codec: e.codec, hardware: e.hardware, encoder: e.encoder });
  }
  return out;
}

export const CODEC_NAMES: Record<Codec, string> = { h264: "H.264", hevc: "HEVC (H.265)", av1: "AV1" };

/** The largest lead-in (seconds back to a keyframe) among the pieces; unknown ones count as 0. */
export const largestLeadIn = (pieces: Piece[], leads: Record<string, number>, key: (p: Piece) => string): number =>
  pieces.reduce((m, p) => Math.max(m, leads[key(p)] ?? 0), 0);
