import { describe, expect, it } from "vitest";
import { buildRequest, fastBlockReason, toSpecs } from "./exportOptions";
import { clipAt, clipsOf, gainAt, hasLaneEdits, levelsOf, patchClip, sanitizeLanes, splitLane, toggleMutePiece } from "./lanes";
import { fullPiece, sanitize, split, trimEdge, type Piece } from "./pieces";

const base = (): Piece[] => [fullPiece("a.mkv", 300, 30, "a")];
const shape = (p: Piece, position = 0) => clipsOf(p, position).map((c) => `${c.start}-${c.end}:${c.state}:${c.volume}`);

describe("audio lanes", () => {
  it("a piece without lanes plays every track whole and sends nothing to the export", () => {
    const [p] = base();
    expect(shape(p)).toEqual(["0-300:on:100"]);
    expect(gainAt(p, 3, 10)).toBe(1);
    expect(levelsOf(p)).toEqual([]);
    expect(toSpecs([p])[0]).not.toHaveProperty("audio");
  });

  it("cuts one track only, and refuses edges and repeated cuts", () => {
    const pieces = splitLane(base(), "a", 1, 100);
    expect(shape(pieces[0], 1)).toEqual(["0-100:on:100", "100-300:on:100"]);
    expect(shape(pieces[0], 0)).toEqual(["0-300:on:100"]);
    expect(splitLane(pieces, "a", 1, 100)).toBe(pieces);
    expect(splitLane(pieces, "a", 1, 0)).toBe(pieces);
    expect(splitLane(pieces, "a", 1, 300)).toBe(pieces);
    expect(splitLane(pieces, "missing", 1, 50)).toBe(pieces);
  });

  it("mutes, deletes, re-levels and restores a single clip without touching the input", () => {
    const start = splitLane(splitLane(base(), "a", 0, 90), "a", 0, 180);
    const muted = patchClip(start, "a", 0, 120, { state: "mute" });
    expect(shape(muted[0])).toEqual(["0-90:on:100", "90-180:mute:100", "180-300:on:100"]);
    expect(shape(start[0])[1]).toBe("90-180:on:100");
    expect([gainAt(muted[0], 0, 89), gainAt(muted[0], 0, 90), gainAt(muted[0], 0, 180)]).toEqual([1, 0, 1]);
    const loud = patchClip(muted, "a", 0, 200, { volume: 500 });
    expect(clipAt(loud[0], 0, 200)?.volume).toBe(200);
    expect(patchClip(loud, "a", 0, 200, { volume: 200 })).toBe(loud);
    const restored = patchClip(muted, "a", 0, 120, { state: "on" });
    expect(gainAt(restored[0], 0, 120)).toBe(1);
  });

  it("joins neighbouring deleted clips into one gap and forgets an untouched lane", () => {
    let pieces = splitLane(base(), "a", 0, 150);
    pieces = patchClip(pieces, "a", 0, 10, { state: "removed" });
    pieces = patchClip(pieces, "a", 0, 200, { state: "removed" });
    expect(shape(pieces[0])).toEqual(["0-300:removed:100"]);
    pieces = patchClip(pieces, "a", 0, 10, { state: "on" });
    expect(pieces[0]).not.toHaveProperty("lanes");
  });

  it("stays lined up through a piece split and a trim", () => {
    let pieces = splitLane(splitLane(base(), "a", 0, 100), "a", 0, 200);
    pieces = patchClip(pieces, "a", 0, 150, { state: "mute" });
    pieces = split(pieces, 5, "b")!.pieces; // source frame 150
    expect(shape(pieces[0])).toEqual(["0-100:on:100", "100-150:mute:100"]);
    expect(shape(pieces[1])).toEqual(["150-200:mute:100", "200-300:on:100"]);
    // Editing one half leaves the other alone.
    const edited = patchClip(pieces, "b", 0, 160, { state: "on" });
    expect(clipAt(edited[0], 0, 120)?.state).toBe("mute");
    const trimmed = trimEdge(edited, "b", "in", 220, 300);
    expect(shape(trimmed[1])).toEqual(["220-300:on:100"]);
  });

  it("mutes all tracks of a piece within its range only, and brings back only muted clips", () => {
    const trimmed = trimEdge(trimEdge(base(), "a", "in", 30, 300), "a", "out", 270, 300);
    let pieces = splitLane(trimmed, "a", 1, 100);
    pieces = patchClip(pieces, "a", 1, 50, { state: "removed" });
    const muted = toggleMutePiece(pieces, "a", [0, 1]);
    expect(shape(muted[0], 0)).toEqual(["30-270:mute:100"]);
    expect(shape(muted[0], 1)).toEqual(["30-100:removed:100", "100-270:mute:100"]);
    expect(gainAt(muted[0], 0, 10)).toBe(1); // outside the piece: untouched
    const back = toggleMutePiece(muted, "a", [0, 1]);
    expect(gainAt(back[0], 0, 100)).toBe(1);
    expect(clipAt(back[0], 1, 50)?.state).toBe("removed");
  });

  it("sends clamped, merged source ranges to the export", () => {
    let pieces = splitLane(splitLane(base(), "a", 0, 60), "a", 0, 120);
    pieces = patchClip(pieces, "a", 0, 10, { state: "mute" });
    pieces = patchClip(pieces, "a", 0, 70, { state: "removed" });
    pieces = patchClip(pieces, "a", 0, 200, { volume: 50 });
    pieces = trimEdge(pieces, "a", "in", 30, 300);
    expect(levelsOf(pieces[0])).toEqual([
      { position: 0, start_frame: 30, end_frame: 120, volume: 0 },
      { position: 0, start_frame: 120, end_frame: 300, volume: 50 },
    ]);
    const req = buildRequest(pieces, [], { mode: "exact", codec: "h264", size: "original", quality: "standard", audio: "separate", container: "mp4" });
    expect(req.pieces[0].audio).toHaveLength(2);
  });

  it("blocks the fast export only for clip edits that reach the file", () => {
    const pieces = toggleMutePiece(base(), "a", [1]);
    expect(hasLaneEdits(pieces, [])).toBe(true);
    expect(hasLaneEdits(pieces, [{ position: 1, mute: true }])).toBe(false);
    expect(fastBlockReason({ compat: null, tracks: [], audio: "separate", pieces })).toMatch(/clips/);
    expect(fastBlockReason({ compat: null, tracks: [], audio: "separate", pieces: base() })).toBeNull();
  });

  it("restores saved lanes and drops what is malformed", () => {
    const raw = {
      0: [{ at: 7, state: "mute", volume: 100 }, { at: 3, state: "on" }, { at: 50, state: "bogus", volume: 999 }],
      1: [{ at: 0, state: "on", volume: 100 }],
      x: [{ at: 0, state: "mute" }],
      2: "no",
    };
    expect(sanitizeLanes(raw)).toEqual({ 0: [{ at: 0, state: "mute", volume: 100 }, { at: 50, state: "on", volume: 200 }] });
    expect(sanitizeLanes(null)).toBeUndefined();
    const saved = JSON.parse(JSON.stringify(toggleMutePiece(base(), "a", [0])));
    const back = sanitize(saved, () => ({ frames: 300, fps: 30 }));
    expect(gainAt(back[0], 0, 5)).toBe(0);
  });
});
