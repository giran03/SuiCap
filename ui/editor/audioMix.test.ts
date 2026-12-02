import { describe, expect, it } from "vitest";
import { fitTracks, hasVolumeChange, meterLevel, needsResync, sanitizeTracks, trackGain } from "./audioMix";

describe("trackGain", () => {
  it("is silent when muted, whatever the volume", () => {
    expect(trackGain({ mute: true, volume: 100 })).toBe(0);
  });
  it("scales by volume percentage, including boosts above 100", () => {
    expect(trackGain({ mute: false, volume: 50 })).toBe(0.5);
    expect(trackGain({ mute: false, volume: 150 })).toBe(1.5);
    expect(trackGain({ mute: false, volume: 0 })).toBe(0);
  });
  it("never goes negative or past 200 %", () => {
    expect(trackGain({ mute: false, volume: -20 })).toBe(0);
    expect(trackGain({ mute: false, volume: 900 })).toBe(2);
  });
});

describe("needsResync", () => {
  it("only reacts to drift beyond the tolerance", () => {
    expect(needsResync(10.05, 10)).toBe(false);
    expect(needsResync(10.2, 10)).toBe(true);
    expect(needsResync(9.8, 10)).toBe(true);
  });
});

describe("meterLevel", () => {
  it("is empty for silence and bad input", () => {
    expect(meterLevel(0)).toBe(0);
    expect(meterLevel(NaN)).toBe(0);
    expect(meterLevel(-1)).toBe(0);
    expect(meterLevel(0.0001)).toBe(0); // -80 dB
  });
  it("is full at 0 dB and above", () => {
    expect(meterLevel(1)).toBe(1);
    expect(meterLevel(3)).toBe(1);
  });
  it("is linear in dB between -60 and 0", () => {
    expect(meterLevel(0.1)).toBeCloseTo(2 / 3); // -20 dB
    expect(meterLevel(0.001)).toBeCloseTo(0); // -60 dB
    expect(meterLevel(0.5)).toBeGreaterThan(meterLevel(0.1));
  });
});

describe("fitTracks", () => {
  it("adds defaults for new positions and keeps existing edits", () => {
    const out = fitTracks([{ position: 1, mute: true, volume: 40 }], 3);
    expect(out).toEqual([
      { position: 0, mute: false, volume: 100 },
      { position: 1, mute: true, volume: 40 },
      { position: 2, mute: false, volume: 100 },
    ]);
  });
  it("keeps edits beyond the count out of the list but does not lose them when it grows again", () => {
    const old = [{ position: 2, mute: true, volume: 10 }];
    expect(fitTracks(old, 1)).toEqual([{ position: 0, mute: false, volume: 100 }]);
    expect(fitTracks(old, 3)[2]).toEqual({ position: 2, mute: true, volume: 10 });
  });
  it("handles no audio", () => {
    expect(fitTracks([], 0)).toEqual([]);
  });
});

describe("sanitizeTracks", () => {
  it("drops junk, duplicates and clamps volume", () => {
    const out = sanitizeTracks([
      { position: 1, mute: true, volume: 999 },
      { position: 1, mute: false, volume: 5 },
      { position: -1, mute: false, volume: 5 },
      { position: 0.5 },
      { position: 0, volume: "x" },
      null,
    ]);
    expect(out).toEqual([
      { position: 0, mute: false, volume: 100 },
      { position: 1, mute: true, volume: 200 },
    ]);
    expect(sanitizeTracks("nope")).toEqual([]);
  });
});

describe("hasVolumeChange", () => {
  it("ignores muted tracks and default volume", () => {
    expect(hasVolumeChange([{ position: 0, mute: false, volume: 100 }])).toBe(false);
    expect(hasVolumeChange([{ position: 0, mute: true, volume: 20 }])).toBe(false);
    expect(hasVolumeChange([{ position: 0, mute: false, volume: 90 }])).toBe(true);
  });
});
