// Undo / redo for the piece list. Snapshots are plain references: every edit builds a new array
// (see pieces.ts), so keeping the old ones is cheap. Capped so a long session cannot grow forever.
export const HISTORY_CAP = 200;

export class History<T> {
  #past: T[] = [];
  #future: T[] = [];

  get canUndo() {
    return this.#past.length > 0;
  }
  get canRedo() {
    return this.#future.length > 0;
  }
  get undoDepth() {
    return this.#past.length;
  }
  get redoDepth() {
    return this.#future.length;
  }

  /** Remember the state as it was before an edit. A new edit clears whatever could be redone. */
  record(before: T) {
    this.#past.push(before);
    if (this.#past.length > HISTORY_CAP) this.#past.shift();
    this.#future = [];
  }

  /** The state to go back to, or null. `current` becomes redo-able. */
  undo(current: T): T | null {
    const prev = this.#past.pop();
    if (prev === undefined) return null;
    this.#future.push(current);
    return prev;
  }

  redo(current: T): T | null {
    const next = this.#future.pop();
    if (next === undefined) return null;
    this.#past.push(current);
    return next;
  }

  clear() {
    this.#past = [];
    this.#future = [];
  }
}

/** Ctrl+Z is undo, Ctrl+Y and Ctrl+Shift+Z are redo. */
export function historyKey(e: { key: string; ctrlKey: boolean; metaKey?: boolean; shiftKey: boolean; altKey?: boolean }): "undo" | "redo" | null {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return null;
  const k = e.key.toLowerCase();
  if (k === "z") return e.shiftKey ? "redo" : "undo";
  if (k === "y" && !e.shiftKey) return "redo";
  return null;
}
