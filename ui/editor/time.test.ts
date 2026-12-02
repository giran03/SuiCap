import { describe, expect, it } from "vitest";
import { formatBytes, formatTimecode, keyframeLeadIn, seekTimeForFrame, stripWindow } from "./time";

describe("formatTimecode", () => {
  it("formats hours, minutes, seconds and centiseconds", () => {
    expect(formatTimecode(4503.4)).toBe("1:15:03.40");
    expect(formatTimecode(0)).toBe("0:00:00.00");
    expect(formatTimecode(59.999)).toBe("0:00:59.99");
  });
  it("can drop the fraction and clamps negatives", () => {
    expect(formatTimecode(61.9, 0)).toBe("0:01:01");
    expect(formatTimecode(-5)).toBe("0:00:00.00");
  });
});

describe("formatBytes", () => {
  it("scales units", () => {
    expect(formatBytes(83 * 1024 ** 2)).toBe("83.0 MB");
    expect(formatBytes(2.5 * 1024 ** 3)).toBe("2.50 GB");
  });
  it("shows a dash for nothing", () => {
    expect(formatBytes(0)).toBe("—");
    expect(formatBytes(NaN)).toBe("—");
  });
});

describe("seekTimeForFrame", () => {
  it("aims at the middle of the frame", () => {
    expect(seekTimeForFrame(30, 30)).toBeCloseTo(1.01667, 4);
  });
});

describe("stripWindow", () => {
  it("frames a short clip with padding", () => {
    const [a, b] = stripWindow(4492.18, 4510.62, 4503.4, 6133);
    expect(a).toBeLessThan(4492.18);
    expect(b).toBeGreaterThan(4510.62);
    expect(b - a).toBeLessThan(60);
  });
  it("follows the playhead when the selection is the whole file", () => {
    const [a, b] = stripWindow(0, 6133, 3000, 6133);
    expect(a).toBeCloseTo(2970);
    expect(b).toBeCloseTo(3030);
  });
  it("stays inside the recording and keeps a minimum width", () => {
    expect(stripWindow(0, 1, 0.5, 6133)[0]).toBe(0);
    const [a, b] = stripWindow(6130, 6133, 6132, 6133);
    expect(b).toBeLessThanOrEqual(6133);
    expect(b - a).toBeGreaterThanOrEqual(10);
  });
  it("never exceeds a very short file", () => {
    const [a, b] = stripWindow(0, 4, 2, 4);
    expect([a, b]).toEqual([0, 4]);
  });
});

describe("keyframeLeadIn", () => {
  it("measures back to the nearest keyframe at or before In", () => {
    expect(keyframeLeadIn([4480, 4491.7, 4500], 4492.18)).toBeCloseTo(0.48, 5);
  });
  it("is zero when In sits on a keyframe or none is known", () => {
    expect(keyframeLeadIn([4492.18], 4492.18)).toBe(0);
    expect(keyframeLeadIn([], 10)).toBe(0);
  });
});
