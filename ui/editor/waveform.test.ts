import { describe, expect, it } from "vitest";
import { bucketsFor, sliceWave, WAVE_MAX_BUCKETS, WAVE_MIN_BUCKETS } from "./waveform";

describe("bucketsFor", () => {
  it("stays inside the backend's limits", () => {
    expect(bucketsFor(1)).toBe(WAVE_MIN_BUCKETS);
    expect(bucketsFor(100000)).toBe(WAVE_MAX_BUCKETS);
    expect(bucketsFor(300)).toBe(600);
  });
});

describe("sliceWave", () => {
  const wave = [0.1, 0.2, 0.9, 0.3, 0.4, 0.5, 0.6, 0.7]; // 8 buckets over 8 s
  it("takes the loudest bucket in each bar", () => {
    expect(sliceWave(wave, 8, 0, 8, 2)).toEqual([0.9, 0.7]);
    expect(sliceWave(wave, 8, 0, 8, 8)).toEqual(wave);
  });
  it("maps a slice of the source", () => {
    expect(sliceWave(wave, 8, 4, 6, 2)).toEqual([0.4, 0.5]);
  });
  it("keeps short peaks when shrinking", () => {
    expect(sliceWave(wave, 8, 0, 8, 1)).toEqual([0.9]);
  });
  it("repeats buckets when stretching", () => {
    expect(sliceWave([0.2, 0.8], 2, 0, 2, 4)).toEqual([0.2, 0.2, 0.8, 0.8]);
  });
  it("returns silence for no data or an empty slice", () => {
    expect(sliceWave([], 8, 0, 8, 3)).toEqual([0, 0, 0]);
    expect(sliceWave(wave, 8, 3, 3, 2)).toEqual([0, 0]);
    expect(sliceWave(wave, 0, 0, 8, 2)).toEqual([0, 0]);
  });
  it("clamps a slice that runs past the source", () => {
    expect(sliceWave(wave, 8, 6, 12, 2)).toEqual([0.7, 0.7]);
  });
});
