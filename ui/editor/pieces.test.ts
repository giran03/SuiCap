import { describe, expect, it } from "vitest";
import {
  boundaries, boundaryAfter, boundaryBefore, dropIndex, fullPiece, isContinuation, keepOnly, layout, locate, MAX_PIECES, move,
  pieceSeconds, programTimeOf, programTimeOfFrame, remove, sanitize, sourceFrameAt, split, totalSeconds, trimEdge, type Piece,
} from "./pieces";

const piece = (id: string, inF: number, outF: number, fps = 30, path = `${id}.mkv`): Piece => ({ id, path, inFrame: inF, outFrame: outF, fps });

describe("durations and layout", () => {
  it("measures a piece in seconds", () => {
    expect(pieceSeconds(piece("a", 0, 60))).toBe(2);
    expect(pieceSeconds(piece("a", 30, 150, 60))).toBe(2);
  });
  it("places pieces back to back with no gaps", () => {
    const ps = [piece("a", 0, 60), piece("b", 30, 120), piece("c", 0, 30)];
    expect(layout(ps)).toEqual([{ start: 0, end: 2 }, { start: 2, end: 5 }, { start: 5, end: 6 }]);
    expect(totalSeconds(ps)).toBe(6);
  });
  it("handles an empty project", () => {
    expect(layout([])).toEqual([]);
    expect(totalSeconds([])).toBe(0);
    expect(locate([], 3)).toBeNull();
    expect(boundaries([])).toEqual([]);
  });
  it("builds a full-length piece and never an empty one", () => {
    expect(fullPiece("x.mkv", 300, 30, "id1")).toEqual({ id: "id1", path: "x.mkv", inFrame: 0, outFrame: 300, fps: 30 });
    expect(fullPiece("x.mkv", 0, 30).outFrame).toBe(1);
  });
});

describe("locate and time mapping", () => {
  const ps = [piece("a", 0, 60), piece("b", 300, 390), piece("c", 0, 30)];
  it("finds the piece under a program time and the offset into it", () => {
    expect(locate(ps, 0.5)).toEqual({ index: 0, offset: 0.5 });
    expect(locate(ps, 2)).toEqual({ index: 1, offset: 0 }); // a boundary belongs to the next piece
    expect(locate(ps, 4.5)).toEqual({ index: 1, offset: 2.5 });
  });
  it("clamps before the start and after the end", () => {
    expect(locate(ps, -3)).toEqual({ index: 0, offset: 0 });
    const end = locate(ps, 999)!;
    expect(end.index).toBe(2);
    expect(end.offset).toBeCloseTo(1);
  });
  it("maps an offset to the source frame, staying inside the piece", () => {
    expect(sourceFrameAt(ps[1], 0)).toBe(300);
    expect(sourceFrameAt(ps[1], 1)).toBe(330);
    expect(sourceFrameAt(ps[1], 1.0166)).toBe(330); // not yet the next frame
    expect(sourceFrameAt(ps[1], 99)).toBe(389);
    expect(sourceFrameAt(ps[1], -5)).toBe(300);
  });
  it("converts source time back to program time and clamps to the piece", () => {
    expect(programTimeOf(ps, 1, 11)).toBeCloseTo(3); // piece b starts at source 10 s
    expect(programTimeOf(ps, 1, 0)).toBeCloseTo(2);
    expect(programTimeOf(ps, 1, 999)).toBeCloseTo(5);
    expect(programTimeOf(ps, 9, 1)).toBe(0);
  });
  it("gives the program time of a source frame", () => {
    expect(programTimeOfFrame(ps, 1, 330)).toBeCloseTo(3);
    expect(programTimeOfFrame(ps, 1, 0)).toBeCloseTo(2);
    expect(programTimeOfFrame(ps, 1, 9999)).toBeCloseTo(5);
  });
  it("copes with different frame rates", () => {
    const mixed = [piece("a", 0, 60, 30), piece("b", 0, 120, 60)];
    expect(totalSeconds(mixed)).toBe(4);
    expect(locate(mixed, 3)).toEqual({ index: 1, offset: 1 });
    expect(sourceFrameAt(mixed[1], 1)).toBe(60);
  });
});

describe("split", () => {
  it("cuts the piece under the playhead in two, first half keeps the id", () => {
    const r = split([piece("a", 0, 120)], 1, "b")!;
    expect(r.index).toBe(0);
    expect(r.pieces.map((p) => [p.id, p.inFrame, p.outFrame])).toEqual([["a", 0, 30], ["b", 30, 120]]);
    expect(isContinuation(r.pieces[0], r.pieces[1])).toBe(true);
  });
  it("splits inside a later piece using program time", () => {
    const r = split([piece("a", 0, 60), piece("b", 100, 220)], 3, "c")!;
    expect(r.index).toBe(1);
    expect(r.pieces.map((p) => [p.id, p.inFrame, p.outFrame])).toEqual([["a", 0, 60], ["b", 100, 130], ["c", 130, 220]]);
  });
  it("keeps the total length unchanged", () => {
    const ps = [piece("a", 0, 60), piece("b", 100, 220)];
    expect(totalSeconds(split(ps, 3.2, "c")!.pieces)).toBeCloseTo(totalSeconds(ps));
  });
  it("refuses a cut on a piece's first frame, at the very end, or on nothing", () => {
    expect(split([piece("a", 0, 60)], 0, "b")).toBeNull();
    expect(split([piece("a", 0, 60), piece("b", 0, 60)], 2, "c")).toBeNull();
    expect(split([piece("a", 0, 60)], 999, "b")).toBeNull();
    expect(split([], 1, "b")).toBeNull();
  });
  it("respects the piece cap", () => {
    const many = Array.from({ length: MAX_PIECES }, (_, i) => piece(`p${i}`, 0, 60));
    expect(split(many, 1, "x")).toBeNull();
  });
  it("does not mutate its input", () => {
    const ps = [piece("a", 0, 120)];
    split(ps, 1, "b");
    expect(ps).toEqual([piece("a", 0, 120)]);
  });
});

describe("remove", () => {
  const ps = [piece("a", 0, 30), piece("b", 0, 30), piece("c", 0, 30)];
  it("removes a piece and selects the one that took its place", () => {
    expect(remove(ps, "b").next).toBe("c");
    expect(remove(ps, "b").pieces.map((p) => p.id)).toEqual(["a", "c"]);
  });
  it("falls back to the previous piece at the end", () => {
    expect(remove(ps, "c").next).toBe("b");
  });
  it("returns nothing selected when the last piece goes", () => {
    const r = remove([piece("a", 0, 30)], "a");
    expect(r.pieces).toEqual([]);
    expect(r.next).toBeNull();
  });
  it("ignores an unknown id", () => {
    expect(remove(ps, "zzz")).toEqual({ pieces: ps, next: null });
  });
});

describe("keepOnly", () => {
  const ps = [piece("a", 0, 100), piece("b", 50, 200), piece("c", 0, 30)];
  it("drops every other piece and cuts the kept one to the range", () => {
    expect(keepOnly(ps, "b", 80, 120)).toEqual([piece("b", 80, 120)]);
  });
  it("clamps the range to what the piece holds", () => {
    expect(keepOnly(ps, "b", 0, 9999)).toEqual([piece("b", 50, 200)]);
  });
  it("keeps at least one frame, even for an inverted range", () => {
    const [kept] = keepOnly(ps, "b", 150, 100);
    expect(kept.outFrame - kept.inFrame).toBeGreaterThanOrEqual(1);
    expect(kept.inFrame).toBe(150);
  });
  it("leaves the project alone for an unknown id", () => {
    expect(keepOnly(ps, "zzz", 0, 10)).toBe(ps);
  });
});

describe("trimEdge", () => {
  const ps = [piece("a", 100, 200)];
  it("moves the In edge, never past the Out edge", () => {
    expect(trimEdge(ps, "a", "in", 120, 500)[0].inFrame).toBe(120);
    expect(trimEdge(ps, "a", "in", 999, 500)[0].inFrame).toBe(199);
  });
  it("moves the Out edge, never before In or past the source", () => {
    expect(trimEdge(ps, "a", "out", 150, 500)[0].outFrame).toBe(150);
    expect(trimEdge(ps, "a", "out", 10, 500)[0].outFrame).toBe(101);
    expect(trimEdge(ps, "a", "out", 9999, 500)[0].outFrame).toBe(500);
  });
  it("gives removed material back when the edge is dragged out again", () => {
    const cut = trimEdge(ps, "a", "in", 150, 500);
    expect(trimEdge(cut, "a", "in", 100, 500)[0].inFrame).toBe(100);
    expect(trimEdge(cut, "a", "in", -50, 500)[0].inFrame).toBe(0);
  });
  it("rounds to whole frames and returns the same array when nothing changes", () => {
    expect(trimEdge(ps, "a", "in", 120.4, 500)[0].inFrame).toBe(120);
    expect(trimEdge(ps, "a", "in", 100, 500)).toBe(ps);
    expect(trimEdge(ps, "zzz", "in", 1, 500)).toBe(ps);
  });
});

describe("move", () => {
  const ps = [piece("a", 0, 1), piece("b", 0, 1), piece("c", 0, 1)];
  it("reorders and clamps the target", () => {
    expect(move(ps, 0, 2).map((p) => p.id)).toEqual(["b", "c", "a"]);
    expect(move(ps, 2, 0).map((p) => p.id)).toEqual(["c", "a", "b"]);
    expect(move(ps, 0, 99).map((p) => p.id)).toEqual(["b", "c", "a"]);
  });
  it("is a no-op for the same slot or a bad index", () => {
    expect(move(ps, 1, 1)).toBe(ps);
    expect(move(ps, 7, 0)).toBe(ps);
    expect(move(ps, 2, 99)).toBe(ps);
  });
  it("finds the drop slot from the other pieces' centres", () => {
    expect(dropIndex([10, 30, 50], 5)).toBe(0);
    expect(dropIndex([10, 30, 50], 35)).toBe(2);
    expect(dropIndex([10, 30, 50], 500)).toBe(3);
  });
});

describe("sanitize", () => {
  const info = (path: string) => (path === "a.mkv" ? { frames: 300, fps: 60 } : path === "b.mkv" ? { frames: 100, fps: 30 } : undefined);
  it("returns nothing for non-lists", () => {
    expect(sanitize(null, info)).toEqual([]);
    expect(sanitize({}, info)).toEqual([]);
  });
  it("drops malformed, duplicate and unknown pieces", () => {
    const raw = [
      { id: "1", path: "a.mkv", inFrame: 10, outFrame: 50 },
      { id: "1", path: "a.mkv", inFrame: 0, outFrame: 5 },
      { id: "2", path: "gone.mkv", inFrame: 0, outFrame: 5 },
      { path: "a.mkv" },
      null,
      "x",
      { id: 3, path: "a.mkv" },
    ];
    expect(sanitize(raw, info).map((p) => p.id)).toEqual(["1"]);
  });
  it("clamps the range to the file and takes the frame rate from it", () => {
    const [p] = sanitize([{ id: "1", path: "b.mkv", inFrame: -5, outFrame: 9999, fps: 12 }], info);
    expect(p).toEqual({ id: "1", path: "b.mkv", inFrame: 0, outFrame: 100, fps: 30 });
  });
  it("repairs an inverted or non-numeric range", () => {
    const [p, q] = sanitize(
      [{ id: "1", path: "b.mkv", inFrame: 80, outFrame: 20 }, { id: "2", path: "b.mkv", inFrame: "x", outFrame: NaN }],
      info,
    );
    expect(p.outFrame - p.inFrame).toBeGreaterThanOrEqual(1);
    expect([q.inFrame, q.outFrame]).toEqual([0, 100]);
  });
  it("caps the number of pieces", () => {
    const raw = Array.from({ length: MAX_PIECES + 20 }, (_, i) => ({ id: `p${i}`, path: "b.mkv", inFrame: 0, outFrame: 10 }));
    expect(sanitize(raw, info)).toHaveLength(MAX_PIECES);
  });
});

describe("boundaries", () => {
  const ps = [piece("a", 0, 60), piece("b", 0, 90), piece("c", 0, 30)];
  it("lists every piece start and the end", () => {
    expect(boundaries(ps)).toEqual([0, 2, 5, 6]);
  });
  it("finds the next boundary after the playhead", () => {
    expect(boundaryAfter(ps, 0)).toBe(2);
    expect(boundaryAfter(ps, 2)).toBe(5);
    expect(boundaryAfter(ps, 5.5)).toBe(6);
    expect(boundaryAfter(ps, 6)).toBeNull();
  });
  it("finds the previous boundary, first going to the start of the current piece", () => {
    expect(boundaryBefore(ps, 3)).toBe(2);
    expect(boundaryBefore(ps, 2)).toBe(0);
    expect(boundaryBefore(ps, 0)).toBeNull();
    expect(boundaryBefore(ps, 6)).toBe(5);
  });
});
