import { describe, expect, it } from "vitest";
import { buildRequest, codecChoices, CUSTOM_PRESET, EXPORT_PRESETS, fastBlockReason, largestLeadIn, toSpecs, type ExportChoices } from "./exportOptions";
import type { Piece } from "./pieces";

const pieces: Piece[] = [
  { id: "a", path: "a.mkv", inFrame: 10, outFrame: 70, fps: 30 },
  { id: "b", path: "b.mkv", inFrame: 0, outFrame: 90, fps: 30 },
];
const tracks = [{ position: 0, mute: false, volume: 100 }, { position: 1, mute: true, volume: 30 }];
const choices: ExportChoices = { mode: "exact", codec: "h264", size: "p720", quality: "standard", audio: "separate", container: "mp4" };

describe("fastBlockReason", () => {
  const ok = { lossless: true, reason: null };
  it("allows Fast when compatible, untouched volume and separate tracks", () => {
    expect(fastBlockReason({ compat: ok, tracks, audio: "separate" })).toBeNull();
  });
  it("is allowed while the compatibility check is still running", () => {
    expect(fastBlockReason({ compat: null, tracks, audio: "separate" })).toBeNull();
  });
  it("shows the backend's reason when sources differ", () => {
    expect(fastBlockReason({ compat: { lossless: false, reason: "Clip 3 is 1280×720." }, tracks, audio: "separate" })).toBe("Clip 3 is 1280×720.");
    expect(fastBlockReason({ compat: { lossless: false, reason: null }, tracks, audio: "separate" })).toMatch(/re-encoding/);
  });
  it("blocks on mixdown and on a changed volume, but not on a muted track", () => {
    expect(fastBlockReason({ compat: ok, tracks, audio: "mixdown" })).toMatch(/one track/);
    expect(fastBlockReason({ compat: ok, tracks: [{ position: 0, mute: false, volume: 80 }], audio: "separate" })).toMatch(/volume/);
    expect(fastBlockReason({ compat: ok, tracks: [{ position: 0, mute: true, volume: 80 }], audio: "separate" })).toBeNull();
  });
});

describe("buildRequest", () => {
  it("uses the backend's snake_case piece fields and the chosen options", () => {
    expect(toSpecs(pieces)).toEqual([
      { path: "a.mkv", start_frame: 10, end_frame: 70 },
      { path: "b.mkv", start_frame: 0, end_frame: 90 },
    ]);
    const r = buildRequest(pieces, tracks, choices);
    expect(r).toMatchObject({ mode: "exact", container: "mp4", codec: "h264", size: { kind: "p720" }, quality: "standard", audio: "separate" });
    expect(r.tracks).toEqual(tracks);
    expect(r.pieces).toHaveLength(2);
  });

  it("sends the size limit only when a preset set one", () => {
    expect(buildRequest(pieces, tracks, choices)).not.toHaveProperty("target_mb");
    expect(buildRequest(pieces, tracks, { ...choices, targetMb: 10 }).target_mb).toBe(10);
  });
});

describe("export presets", () => {
  it("start with Custom and have unique ids", () => {
    expect(EXPORT_PRESETS[0].id).toBe(CUSTOM_PRESET);
    expect(new Set(EXPORT_PRESETS.map((p) => p.id)).size).toBe(EXPORT_PRESETS.length);
  });
  it("set either a size limit or a size and quality, never both", () => {
    for (const p of EXPORT_PRESETS.slice(1)) {
      const limit = p.targetMb !== undefined;
      expect(limit ? p.size === undefined && p.quality === undefined : p.size !== undefined && p.quality !== undefined, p.id).toBe(true);
    }
  });
});

describe("codecChoices", () => {
  it("keeps the best encoder of each codec, in order", () => {
    const out = codecChoices([
      { codec: "av1", encoder: "av1_nvenc", hardware: true },
      { codec: "h264", encoder: "h264_nvenc", hardware: true },
      { codec: "h264", encoder: "libopenh264", hardware: false },
    ]);
    expect(out.map((c) => [c.codec, c.encoder])).toEqual([["av1", "av1_nvenc"], ["h264", "h264_nvenc"]]);
  });
});

describe("largestLeadIn", () => {
  it("takes the maximum over pieces, ignoring unknown ones", () => {
    const key = (p: Piece) => p.id;
    expect(largestLeadIn(pieces, { a: 0.4, b: 0.9 }, key)).toBe(0.9);
    expect(largestLeadIn(pieces, { a: 0.4 }, key)).toBe(0.4);
    expect(largestLeadIn([], {}, key)).toBe(0);
  });
});
