// The pure model of "Cut & Join" (.docs/editor_plan.md §2): a project is an ordered list of pieces,
// each a frame range [inFrame, outFrame) of one source, played end to end. Every function returns
// new arrays and never mutates its input, so history can keep plain snapshots. Ported from Clipper's
// sequence.ts without effects (speed, fades, colour) and with the SuiCap edit actions added.
import { sanitizeLanes, type Lanes } from "./lanes";
import { clamp } from "./time";

export interface Piece {
  id: string;
  path: string;
  inFrame: number;
  outFrame: number;
  fps: number;
  /** Per-track audio edits (see lanes.ts); absent when the audio is untouched. */
  lanes?: Lanes;
}

export interface Span {
  start: number;
  end: number;
}

export const MIN_PIECE_FRAMES = 1;
export const MAX_PIECES = 200;
/** Absorbs floating point noise when turning seconds into frame numbers. */
const FRAME_EPS = 1e-4;

let counter = 0;
export const newPieceId = () => `p${Date.now().toString(36)}${(counter++).toString(36)}`;

export const pieceFrames = (p: Piece) => p.outFrame - p.inFrame;
export const pieceSeconds = (p: Piece) => pieceFrames(p) / p.fps;
export const totalSeconds = (pieces: Piece[]) => pieces.reduce((sum, p) => sum + pieceSeconds(p), 0);

/** A whole file as one piece. */
export const fullPiece = (path: string, totalFrames: number, fps: number, id = newPieceId()): Piece => ({
  id,
  path,
  inFrame: 0,
  outFrame: Math.max(MIN_PIECE_FRAMES, Math.round(totalFrames)),
  fps,
});

/** Where every piece sits on the timeline, back to back with no gaps. */
export function layout(pieces: Piece[]): Span[] {
  let at = 0;
  return pieces.map((p) => {
    const span = { start: at, end: at + pieceSeconds(p) };
    at = span.end;
    return span;
  });
}

/**
 * The piece under program time `t` and how far into it (seconds). A boundary belongs to the piece
 * that starts there. Clamps to both ends; the very end maps to the end of the last piece.
 */
export function locate(pieces: Piece[], t: number): { index: number; offset: number } | null {
  if (!pieces.length) return null;
  const spans = layout(pieces);
  const total = spans[spans.length - 1].end;
  const time = clamp(t, 0, total);
  let index = spans.findIndex((s) => time >= s.start && time < s.end);
  if (index === -1) index = spans.length - 1;
  return { index, offset: time - spans[index].start };
}

/** Source frame shown `offset` seconds into a piece, kept inside the piece. */
export const sourceFrameAt = (p: Piece, offset: number) =>
  clamp(p.inFrame + Math.floor(offset * p.fps + FRAME_EPS), p.inFrame, p.outFrame - 1);

/** Program time of source time `sourceSec` inside piece `index`, clamped to the piece. */
export function programTimeOf(pieces: Piece[], index: number, sourceSec: number): number {
  const p = pieces[index];
  if (!p) return 0;
  const start = layout(pieces)[index].start;
  return start + clamp(sourceSec - p.inFrame / p.fps, 0, pieceSeconds(p));
}

/** Program time at the start of the frame that `frame` (a source frame) occupies in piece `index`. */
export function programTimeOfFrame(pieces: Piece[], index: number, frame: number): number {
  const p = pieces[index];
  if (!p) return 0;
  return layout(pieces)[index].start + clamp(frame - p.inFrame, 0, pieceFrames(p)) / p.fps;
}

/** True when `b` simply carries on where `a` stops in the same source (a split, not a join). */
export const isContinuation = (a: Piece, b: Piece) => a.path === b.path && a.outFrame === b.inFrame;

/**
 * Cuts the piece under program time `t` in two. The first half keeps the id. Returns null when `t`
 * does not fall strictly inside a piece (on its first frame or past the end), or the cap is reached.
 */
export function split(pieces: Piece[], t: number, newId: string): { pieces: Piece[]; index: number } | null {
  if (pieces.length >= MAX_PIECES) return null;
  if (!pieces.length || t >= totalSeconds(pieces)) return null;
  const at = locate(pieces, t);
  if (!at) return null;
  const p = pieces[at.index];
  const frame = sourceFrameAt(p, at.offset);
  if (frame <= p.inFrame || frame >= p.outFrame) return null;
  const next = [...pieces];
  next.splice(at.index, 1, { ...p, outFrame: frame }, { ...p, id: newId, inFrame: frame });
  return { pieces: next, index: at.index };
}

/** Removes a piece. `next` is the id of the neighbour that takes its place (the one after, else before). */
export function remove(pieces: Piece[], id: string): { pieces: Piece[]; next: string | null } {
  const at = pieces.findIndex((p) => p.id === id);
  if (at === -1) return { pieces, next: null };
  const rest = pieces.filter((p) => p.id !== id);
  return { pieces: rest, next: rest[Math.min(at, rest.length - 1)]?.id ?? null };
}

/**
 * Keeps only one piece, cut down to source frames [inF, outF] (clamped to what the piece holds).
 * Everything else is removed: the "cut out the highlight" action.
 */
export function keepOnly(pieces: Piece[], id: string, inF: number, outF: number): Piece[] {
  const p = pieces.find((x) => x.id === id);
  if (!p) return pieces;
  const a = clamp(Math.round(inF), p.inFrame, p.outFrame - MIN_PIECE_FRAMES);
  const b = clamp(Math.round(outF), a + MIN_PIECE_FRAMES, p.outFrame);
  return [{ ...p, inFrame: a, outFrame: b }];
}

/**
 * Moves one edge of a piece to a source frame, never past the other edge or the source's ends.
 * Frames past the old edge come back from the source: removing material is never destructive.
 */
export function trimEdge(pieces: Piece[], id: string, edge: "in" | "out", frame: number, sourceFrames: number): Piece[] {
  const at = pieces.findIndex((p) => p.id === id);
  if (at === -1) return pieces;
  const p = pieces[at];
  const f = Math.round(frame);
  const moved =
    edge === "in"
      ? { ...p, inFrame: clamp(f, 0, p.outFrame - MIN_PIECE_FRAMES) }
      : { ...p, outFrame: clamp(f, p.inFrame + MIN_PIECE_FRAMES, Math.max(sourceFrames, p.inFrame + MIN_PIECE_FRAMES)) };
  if (moved.inFrame === p.inFrame && moved.outFrame === p.outFrame) return pieces;
  const next = [...pieces];
  next[at] = moved;
  return next;
}

export function move(pieces: Piece[], from: number, to: number): Piece[] {
  if (from === to || from < 0 || from >= pieces.length) return pieces;
  const target = clamp(to, 0, pieces.length - 1);
  if (target === from) return pieces;
  const next = [...pieces];
  const [moved] = next.splice(from, 1);
  next.splice(target, 0, moved);
  return next;
}

/** Index a dragged piece lands on, given the horizontal centres of the other pieces. */
export function dropIndex(centres: number[], x: number): number {
  return centres.filter((c) => c < x).length;
}

export type SourceInfo = { frames: number; fps: number };

const finite = (v: unknown, fallback: number) => (typeof v === "number" && Number.isFinite(v) ? v : fallback);

/**
 * Turns saved data back into pieces: drops anything malformed, duplicated or pointing at a file that
 * cannot be found, clamps the frame ranges to what the file now holds, and takes the frame rate from
 * the file. At most MAX_PIECES come back.
 */
export function sanitize(raw: unknown, info: (path: string) => SourceInfo | undefined): Piece[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: Piece[] = [];
  for (const item of raw) {
    if (out.length >= MAX_PIECES) break;
    if (!item || typeof item !== "object") continue;
    const c = item as Record<string, unknown>;
    if (typeof c.id !== "string" || !c.id || seen.has(c.id) || typeof c.path !== "string") continue;
    const src = info(c.path);
    if (!src || !(src.frames >= MIN_PIECE_FRAMES) || !(src.fps > 0)) continue;
    const inFrame = clamp(Math.round(finite(c.inFrame, 0)), 0, src.frames - MIN_PIECE_FRAMES);
    const outFrame = clamp(Math.round(finite(c.outFrame, src.frames)), inFrame + MIN_PIECE_FRAMES, src.frames);
    seen.add(c.id);
    const lanes = sanitizeLanes(c.lanes);
    out.push({ id: c.id, path: c.path, inFrame, outFrame, fps: src.fps, ...(lanes && { lanes }) });
  }
  return out;
}

/** Program times of every piece start plus the very end, ascending. Empty for no pieces. */
export function boundaries(pieces: Piece[]): number[] {
  if (!pieces.length) return [];
  const spans = layout(pieces);
  return [...spans.map((s) => s.start), spans[spans.length - 1].end];
}

/** First boundary strictly after `t` (more than half a frame ahead), or null at the end. */
export function boundaryAfter(pieces: Piece[], t: number, halfFrame = 0.004): number | null {
  return boundaries(pieces).find((b) => b > t + halfFrame) ?? null;
}

/** Last boundary strictly before `t` (more than half a frame behind), or null at the start. */
export function boundaryBefore(pieces: Piece[], t: number, halfFrame = 0.004): number | null {
  const found = boundaries(pieces).filter((b) => b < t - halfFrame);
  return found.length ? found[found.length - 1] : null;
}

/** Source frames cut off before a piece's In and after its Out: what dragging an edge outward gives back. */
export const removedBefore = (p: Piece) => p.inFrame;
export const removedAfter = (p: Piece, sourceFrames: number) => Math.max(0, sourceFrames - p.outFrame);
