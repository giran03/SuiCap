import { describe, expect, it } from "vitest";
import { History, HISTORY_CAP, historyKey } from "./history";

describe("History", () => {
  it("starts empty", () => {
    const h = new History<number>();
    expect(h.canUndo).toBe(false);
    expect(h.canRedo).toBe(false);
    expect(h.undo(1)).toBeNull();
    expect(h.redo(1)).toBeNull();
  });

  it("undoes and redoes through several edits", () => {
    const h = new History<number>();
    let state = 0;
    for (const next of [1, 2, 3]) {
      h.record(state);
      state = next;
    }
    state = h.undo(state)!;
    expect(state).toBe(2);
    state = h.undo(state)!;
    expect(state).toBe(1);
    state = h.redo(state)!;
    expect(state).toBe(2);
    state = h.redo(state)!;
    expect(state).toBe(3);
    expect(h.redo(state)).toBeNull();
  });

  it("clears redo when a new edit is made after undo", () => {
    const h = new History<string>();
    h.record("a");
    h.record("b");
    const back = h.undo("c")!;
    expect(back).toBe("b");
    expect(h.canRedo).toBe(true);
    h.record(back);
    expect(h.canRedo).toBe(false);
  });

  it("caps the number of snapshots, dropping the oldest", () => {
    const h = new History<number>();
    for (let i = 0; i < HISTORY_CAP + 50; i++) h.record(i);
    expect(h.undoDepth).toBe(HISTORY_CAP);
    let last = -1;
    let cur = 9999;
    for (let v = h.undo(cur); v !== null; v = h.undo(cur)) {
      last = v;
      cur = v;
    }
    expect(last).toBe(50); // the first 50 were dropped
  });

  it("keeps snapshots that are arrays untouched", () => {
    const h = new History<number[]>();
    const a = [1, 2];
    h.record(a);
    const b = [1];
    expect(h.undo(b)).toBe(a);
    expect(h.redo(a)).toBe(b);
  });

  it("clear forgets everything", () => {
    const h = new History<number>();
    h.record(1);
    h.undo(2);
    h.clear();
    expect(h.canUndo || h.canRedo).toBe(false);
  });
});

describe("historyKey", () => {
  const key = (k: string, mods: { ctrlKey?: boolean; shiftKey?: boolean; altKey?: boolean } = {}) =>
    historyKey({ key: k, ctrlKey: false, shiftKey: false, ...mods });
  it("maps Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z", () => {
    expect(key("z", { ctrlKey: true })).toBe("undo");
    expect(key("Z", { ctrlKey: true })).toBe("undo");
    expect(key("y", { ctrlKey: true })).toBe("redo");
    expect(key("z", { ctrlKey: true, shiftKey: true })).toBe("redo");
    expect(key("Z", { ctrlKey: true, shiftKey: true })).toBe("redo");
  });
  it("ignores plain keys, other combos and Alt", () => {
    expect(key("z")).toBeNull();
    expect(key("y")).toBeNull();
    expect(key("s", { ctrlKey: true })).toBeNull();
    expect(key("z", { ctrlKey: true, altKey: true })).toBeNull();
    expect(key("y", { ctrlKey: true, shiftKey: true })).toBeNull();
  });
});
