// Multitrack editing: each audio track of a piece can be cut into clips that are muted, deleted or
// given their own volume. A lane is stored on the piece as boundaries in *source* frames covering the
// whole file, so splitting, trimming, reordering and undo keep the audio lined up with no extra work.
// A piece with no lane for a track plays that track untouched. Everything here is pure.
import type { Piece } from "./pieces";
import { clamp } from "./time";

export type ClipState = "on" | "mute" | "removed";

/** A lane boundary: from source frame `at` up to the next one, the track is like this. */
export interface LaneSeg {
  at: number;
  state: ClipState;
  /** Percent, 0..200. */
  volume: number;
}

/** By audio position. Each list is sorted by `at` and starts at frame 0. */
export type Lanes = Record<number, LaneSeg[]>;

/** One clip of a lane as it shows inside a piece: source frames [start, end). */
export interface Clip {
  start: number;
  end: number;
  state: ClipState;
  volume: number;
}

/** What the export gets: `volume` percent for source frames [start_frame, end_frame) of one track. */
export interface Level {
  position: number;
  start_frame: number;
  end_frame: number;
  volume: number;
}

export const MAX_LANE_SEGMENTS = 500;
const WHOLE: LaneSeg[] = [{ at: 0, state: "on", volume: 100 }];

export const laneOf = (p: Piece, position: number): LaneSeg[] => p.lanes?.[position] ?? WHOLE;

const indexAt = (lane: LaneSeg[], frame: number) => {
  let i = 0;
  while (i + 1 < lane.length && lane[i + 1].at <= frame) i++;
  return i;
};

export function clipsOf(p: Piece, position: number): Clip[] {
  const lane = laneOf(p, position);
  const out: Clip[] = [];
  for (let i = 0; i < lane.length; i++) {
    const start = Math.max(lane[i].at, p.inFrame);
    const end = Math.min(lane[i + 1]?.at ?? p.outFrame, p.outFrame);
    if (end > start) out.push({ start, end, state: lane[i].state, volume: lane[i].volume });
  }
  return out;
}

export const clipAt = (p: Piece, position: number, frame: number): Clip | null =>
  clipsOf(p, position).find((c) => frame >= c.start && frame < c.end) ?? null;

/** Linear gain the lane gives source frame `frame`: 1 when untouched, 0 when muted or deleted. */
export function gainAt(p: Piece, position: number, frame: number): number {
  const lane = laneOf(p, position);
  const seg = lane[indexAt(lane, frame)];
  return seg.state === "on" ? seg.volume / 100 : 0;
}

/** Adds a boundary at `frame`; the same array when there is one already. */
function cut(lane: LaneSeg[], frame: number): LaneSeg[] {
  const i = indexAt(lane, frame);
  if (frame <= 0 || lane[i].at === frame) return lane;
  return [...lane.slice(0, i + 1), { ...lane[i], at: frame }, ...lane.slice(i + 1)];
}

/** Puts a lane back on its piece. Neighbouring deleted clips become one gap; untouched lanes are dropped. */
function withLane(p: Piece, position: number, lane: LaneSeg[]): Piece {
  const tidy = lane.filter((s, i) => !(i > 0 && s.state === "removed" && lane[i - 1].state === "removed"));
  const lanes: Lanes = { ...p.lanes, [position]: tidy };
  if (tidy.length === 1 && tidy[0].state === "on" && tidy[0].volume === 100) delete lanes[position];
  const { lanes: _old, ...rest } = p;
  return Object.keys(lanes).length ? { ...rest, lanes } : rest;
}

function replaceIn(pieces: Piece[], id: string, change: (p: Piece) => Piece): Piece[] {
  const at = pieces.findIndex((p) => p.id === id);
  if (at === -1) return pieces;
  const next = change(pieces[at]);
  if (next === pieces[at]) return pieces;
  const out = [...pieces];
  out[at] = next;
  return out;
}

/** Cuts one track of a piece at source frame `frame`. Same array back when there is nothing to cut. */
export function splitLane(pieces: Piece[], id: string, position: number, frame: number): Piece[] {
  return replaceIn(pieces, id, (p) => {
    if (frame <= p.inFrame || frame >= p.outFrame) return p;
    const lane = laneOf(p, position);
    const next = cut(lane, frame);
    if (next === lane || next.length > MAX_LANE_SEGMENTS) return p;
    return withLane(p, position, next);
  });
}

export type ClipPatch = Partial<Pick<LaneSeg, "state" | "volume">>;

/** Changes the clip of one track that holds source frame `frame`. */
export function patchClip(pieces: Piece[], id: string, position: number, frame: number, patch: ClipPatch): Piece[] {
  return replaceIn(pieces, id, (p) => {
    const lane = laneOf(p, position);
    const i = indexAt(lane, frame);
    const seg = { ...lane[i], ...patch };
    seg.volume = clamp(Math.round(seg.volume), 0, 200);
    if (seg.state === lane[i].state && seg.volume === lane[i].volume) return p;
    return withLane(p, position, lane.map((s, k) => (k === i ? seg : s)));
  });
}

/**
 * Mutes every audible clip of the given tracks inside one piece, or brings the muted ones back when
 * none is audible. Deleted clips stay deleted. Clips outside the piece's In/Out are left alone.
 */
export function toggleMutePiece(pieces: Piece[], id: string, positions: number[]): Piece[] {
  return replaceIn(pieces, id, (p) => {
    const audible = positions.some((pos) => clipsOf(p, pos).some((c) => c.state === "on"));
    const from = audible ? "on" : "mute";
    const to: ClipState = audible ? "mute" : "on";
    let out = p;
    for (const pos of positions) {
      if (!clipsOf(out, pos).some((c) => c.state === from)) continue;
      const lane = cut(cut(laneOf(out, pos), out.inFrame), out.outFrame);
      out = withLane(
        out,
        pos,
        lane.map((s) => (s.at >= out.inFrame && s.at < out.outFrame && s.state === from ? { ...s, state: to } : s)),
      );
    }
    return out;
  });
}

/** The parts of a piece's tracks that do not play at 100%, neighbours with the same volume joined. */
export function levelsOf(p: Piece): Level[] {
  const out: Level[] = [];
  for (const position of Object.keys(p.lanes ?? {}).map(Number)) {
    let last: Level | null = null;
    for (const c of clipsOf(p, position)) {
      const volume = c.state === "on" ? c.volume : 0;
      if (volume === 100) {
        last = null;
        continue;
      }
      if (last && last.volume === volume && last.end_frame === c.start) last.end_frame = c.end;
      else out.push((last = { position, start_frame: c.start, end_frame: c.end, volume }));
    }
  }
  return out;
}

/** True when a cut, muted or re-levelled clip reaches the output: a stream copy cannot do that. */
export const hasLaneEdits = (pieces: Piece[], tracks: { position: number; mute: boolean }[]) =>
  pieces.some((p) => levelsOf(p).some((l) => !tracks.some((t) => t.position === l.position && t.mute)));

/** Saved lane data back into lanes: drops malformed entries. Undefined when nothing is left. */
export function sanitizeLanes(raw: unknown): Lanes | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const out: Lanes = {};
  for (const [key, value] of Object.entries(raw)) {
    const position = Number(key);
    if (!Number.isInteger(position) || position < 0 || position > 63 || !Array.isArray(value)) continue;
    const lane: LaneSeg[] = [];
    for (const item of value as Record<string, unknown>[]) {
      if (lane.length >= MAX_LANE_SEGMENTS) break;
      const at = item?.at;
      if (typeof at !== "number" || !Number.isInteger(at) || at < 0) continue;
      if (lane.length && at <= lane[lane.length - 1].at) continue;
      const state: ClipState = item.state === "mute" || item.state === "removed" ? item.state : "on";
      const volume = typeof item.volume === "number" && Number.isFinite(item.volume) ? clamp(Math.round(item.volume), 0, 200) : 100;
      lane.push({ at, state, volume });
    }
    if (!lane.length) continue;
    lane[0] = { ...lane[0], at: 0 };
    if (lane.length > 1 || lane[0].state !== "on" || lane[0].volume !== 100) out[position] = lane;
  }
  return Object.keys(out).length ? out : undefined;
}
