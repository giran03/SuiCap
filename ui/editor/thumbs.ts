// Piece thumbnails: one PNG per (source, frame), cached for the session and fetched two at a time
// so a long project does not start dozens of ffmpeg processes at once.
import { api } from "../api";

const MAX_CACHE = 300;
const cache = new Map<string, Promise<string | null>>();
let running = 0;
const waiting: Array<() => void> = [];
const LIMIT = 2;

function slot(): Promise<void> {
  if (running < LIMIT) {
    running++;
    return Promise.resolve();
  }
  return new Promise((resolve) => waiting.push(() => (running++, resolve())));
}
function release() {
  running--;
  waiting.shift()?.();
}

/** A data URL for the frame at `seconds`, or null when none could be made. */
export function loadThumb(path: string, frame: number, fps: number): Promise<string | null> {
  const key = `${path}|${frame}`;
  let hit = cache.get(key);
  if (!hit) {
    hit = slot().then(async () => {
      try {
        const b64 = await api.editThumbnail(path, frame / fps + 0.001);
        return b64 ? `data:image/png;base64,${b64}` : null;
      } catch {
        return null;
      } finally {
        release();
      }
    });
    cache.set(key, hit);
    if (cache.size > MAX_CACHE) cache.delete(cache.keys().next().value!);
  }
  return hit;
}
