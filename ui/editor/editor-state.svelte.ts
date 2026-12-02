// Editor state for Cut & Join (.docs/editor_plan.md §2): an ordered list of pieces, one playhead in
// program time, two <video> slots that swap at source boundaries, a per-source audio mixer, undo,
// autosave and the export job. Pure logic lives in pieces.ts, history.ts and audioMix.ts; this file
// is the controller that wires them to the <video> elements and the backend.
import {
  api, errorText, mediaUrl, onEditFinished, onEditProgress,
  type AudioTrackFile, type ExportRequest, type MediaInfo, type TrackEdit,
} from "../api";
import { fitTracks, sanitizeTracks, trackGain } from "./audioMix";
import { History } from "./history";
import { clipAt, gainAt, patchClip, splitLane, toggleMutePiece, type Clip, type ClipPatch } from "./lanes";
import {
  boundaryAfter, boundaryBefore, fullPiece, isContinuation, keepOnly, layout, locate, move, newPieceId,
  programTimeOfFrame, remove, sanitize, sourceFrameAt, split, totalSeconds, trimEdge, type Piece,
} from "./pieces";
import { PreviewAudio } from "./previewAudio";
import { clamp, keyframeLeadIn, seekTimeForFrame } from "./time";
import { loadWaveform, waveKey } from "./waveform";

export type ExportPhase = "idle" | "running" | "done" | "failed" | "cancelled";
export type AudioStatus = "none" | "preparing" | "ready" | "unavailable";

export const STORAGE_KEY = "suicap.editor.project.v1";
const LEAD_IN_LOOKBACK_SECONDS = 60;
const LEAD_IN_DEBOUNCE_MS = 250;
const NOTICE_MS = 3600;
/** The "saved" toast stays longer: it is the answer to a long wait and carries a button. */
const SAVED_MS = 5000;
const SHUTTLE_STEPS = [1, 2, 4];
const REVERSE_TICK_MS = 33;
const PRESENT_FALLBACK_MS = 900;
/** A seek that has not finished after this long no longer holds back the next one. */
const SEEK_STUCK_MS = 700;
const SAME_TIME = 1e-6;
/** Volume changes to one clip closer together than this share an undo step. */
const COALESCE_MS = 800;
const DEFAULT_ZOOM_SECONDS = 60;
const MIN_ZOOM_SECONDS = 2;

export const baseName = (path: string) => path.split(/[\\/]/).pop() ?? path;
const normPath = (p: string) => p.replace(/\\/g, "/").toLowerCase();
/** A chosen clip on an audio lane: the one of track `position` in piece `pieceId` holding `frame`. */
export interface ClipRef {
  pieceId: string;
  position: number;
  frame: number;
}

/** Identifies a piece's start for the lead-in cache: the lead-in depends only on the source and In. */
export const leadKey = (p: Piece) => `${p.path}|${p.inFrame}`;

interface Slot {
  path: string;
  src: string;
}
const EMPTY_SLOT: Slot = { path: "", src: "" };

export class Editor {
  /** The project: pieces in output order. Replaced, never mutated, so history can keep snapshots. */
  pieces = $state.raw<Piece[]>([]);
  /** Probed info for every source in the project (and sources removed again this session). */
  metas = $state.raw<Record<string, MediaInfo>>({});
  /** Mute and volume per audio position, for the whole project. */
  tracks = $state.raw<TrackEdit[]>([]);
  /** The chosen audio clip; null means edits act on whole pieces (every track). */
  picked = $state.raw<ClipRef | null>(null);
  /** Paths in the order they first appeared: decides each source's colour. */
  sourceOrder = $state.raw<string[]>([]);

  /** Program time of the playhead, seconds. */
  time = $state(0);
  playing = $state(false);
  /** 0 when not shuttling, else the signed rate: 1, 2, 4 forward or -1, -2, -4 back. */
  shuttle = $state(0);

  /** The two video slots. The active one is on screen; the other preloads the next source. */
  slots = $state<[Slot, Slot]>([EMPTY_SLOT, EMPTY_SLOT]);
  active = $state(0);

  loading = $state(false);
  error = $state("");
  notice = $state("");
  /** A button on the toast (the saved-file toast offers "Show in folder"). */
  noticeAction = $state.raw<{ label: string; run: () => void } | null>(null);
  /** Sources the <video> could not play or load. */
  broken = $state.raw<string[]>([]);
  /** How an exact export writes the audio: each track on its own, or all mixed into one. */
  audioMode = $state<"separate" | "mixdown">("mixdown");
  ffmpeg = $state<boolean | null>(null);
  restored = $state(false);
  /** Set while a picker or dialog is open, so the global keys stay out of its way. */
  overlay = $state(false);

  /** Seconds the timeline strip shows; Infinity fits everything. */
  zoom = $state(DEFAULT_ZOOM_SECONDS);

  /** Lead-in in seconds per `leadKey`; -1 when it could not be read. */
  leads = $state.raw<Record<string, number>>({});
  /** Loudness curves per `waveKey` (source and audio position). */
  waves = $state.raw<Record<string, number[]>>({});
  audioStatus = $state<[AudioStatus, AudioStatus]>(["none", "none"]);
  historyVersion = $state(0);

  exportPhase = $state<ExportPhase>("idle");
  exportPercent = $state(0);
  exportSpeed = $state("");
  exportOutput = $state("");
  exportMessage = $state("");

  // ---- derived -------------------------------------------------------------------------------
  spans = $derived(layout(this.pieces));
  total = $derived(totalSeconds(this.pieces));
  loc = $derived(locate(this.pieces, this.time));
  index = $derived(this.loc?.index ?? -1);
  current = $derived(this.loc ? this.pieces[this.loc.index] : null);
  currentMeta = $derived(this.current ? (this.metas[this.current.path] ?? null) : null);
  fps = $derived(this.current?.fps ?? 30);
  /** Width over height of the exported frame (the first piece's); 16:9 until there is a piece. */
  outputRatio = $derived.by(() => {
    const m = this.pieces[0] ? this.metas[this.pieces[0].path] : undefined;
    return m && m.width > 0 && m.height > 0 ? m.width / m.height : 16 / 9;
  });
  /** Source frame under the playhead. */
  frame = $derived(this.current && this.loc ? sourceFrameAt(this.current, this.loc.offset) : 0);
  sourceFrames = $derived(this.currentMeta?.total_frames ?? this.current?.outFrame ?? 0);
  /** The picked clip as it is now: null once an edit or trim has taken it away. */
  selection = $derived.by<(ClipRef & { index: number; piece: Piece; clip: Clip }) | null>(() => {
    const ref = this.picked;
    if (!ref) return null;
    const index = this.pieces.findIndex((p) => p.id === ref.pieceId);
    if (index < 0) return null;
    const piece = this.pieces[index];
    const clip = clipAt(piece, ref.position, ref.frame);
    return clip ? { ...ref, index, piece, clip } : null;
  });
  exporting = $derived(this.exportPhase === "running");
  canUndo = $derived.by(() => (void this.historyVersion, this.#history.canUndo));
  canRedo = $derived.by(() => (void this.historyVersion, this.#history.canRedo));
  /** One entry per audio position across all sources in use: its title and whether it exists everywhere. */
  trackList = $derived.by(() => {
    const used = [...new Set(this.pieces.map((p) => p.path))].map((p) => this.metas[p]).filter((m): m is MediaInfo => !!m);
    const count = used.reduce((n, m) => Math.max(n, m.audio.length), 0);
    return fitTracks(this.tracks, count).map((t) => {
      const named = used.map((m) => m.audio[t.position]?.title).find((s) => s && s.trim());
      return { ...t, title: named?.trim() || `Track ${t.position + 1}`, inAll: used.every((m) => m.audio.length > t.position) };
    });
  });
  projectJson = $derived(JSON.stringify({ v: 1, pieces: this.pieces, tracks: this.tracks }));
  viewSpan = $derived(Math.max(0.5, Math.min(this.zoom, Math.max(this.total, 0.5))));
  activeAudioStatus = $derived(this.audioStatus[this.active]);

  // ---- internals -----------------------------------------------------------------------------
  videos: [HTMLVideoElement | null, HTMLVideoElement | null] = [null, null];
  #history = new History<Piece[]>();
  #dragBase: Piece[] | null = null;
  #coalesce = { key: "", at: 0 };
  #playIndex = 0;
  #ready: [boolean, boolean] = [false, false];
  #want: [number | null, number | null] = [null, null];
  /** The newest seek asked for while a slot was still seeking, and when that seek began. */
  #queued: [number | null, number | null] = [null, null];
  #seekAt: [number, number] = [0, 0];
  #presenting: number | null = null;
  #presentTimer: ReturnType<typeof setTimeout> | undefined;
  #preKey = "";
  #boundaryTimer: ReturnType<typeof setTimeout> | undefined;
  #noticeTimer: ReturnType<typeof setTimeout> | undefined;
  #leadTimer: ReturnType<typeof setTimeout> | undefined;
  #reverseTimer: ReturnType<typeof setInterval> | undefined;
  #rev = 0;
  #frameCallbacks: [number, number] = [0, 0];
  #audio: [PreviewAudio | null, PreviewAudio | null] = [null, null];
  #audioToken: [number, number] = [0, 0];
  #audioFiles = new Map<string, Promise<AudioTrackFile[] | null>>();
  #metaCache = new Map<string, Promise<MediaInfo>>();
  #leadBusy = false;
  #unlisten: Array<() => void> = [];

  #started: Promise<void> | null = null;

  /**
   * Opens the editor: the first call starts it (on `paths`, or on the last saved project when there
   * are none), later calls add `paths` to the project. Safe to call again and again.
   */
  start(paths: string[] = []): Promise<void> {
    if (!this.#started) return (this.#started = this.init(paths));
    return this.#started.then(() => (paths.length ? this.addFiles(paths) : undefined));
  }

  async init(initial: string[] = []) {
    api.editToolsStatus().then((t) => (this.ffmpeg = t.ffmpeg)).catch(() => (this.ffmpeg = null));
    this.#unlisten.push(
      await onEditProgress((p) => {
        if (this.exportPhase !== "running") return;
        this.exportPercent = clamp(p.percent, 0, 100);
        this.exportSpeed = p.speed;
      }),
      await onEditFinished((r) => {
        if (r.success && r.output) {
          this.exportPhase = "done";
          this.exportPercent = 100;
          this.exportOutput = r.output;
          const saved = r.output;
          this.tell(`Saved ${baseName(saved)}`, { ms: SAVED_MS, action: { label: "Show in folder", run: () => void api.editReveal(saved).catch(() => {}) } });
        } else if (r.cancelled) {
          this.exportPhase = "cancelled";
        } else {
          this.exportPhase = "failed";
          this.exportMessage = r.message || "The export failed.";
        }
      }),
    );
    if (initial.length) await this.addFiles(initial);
    else await this.#restore();
    this.restored = true;
  }

  destroy() {
    this.#unlisten.forEach((u) => u());
    this.#stopReverse();
    this.#clearBoundary();
    this.#cancelPresent();
    clearTimeout(this.#leadTimer);
    clearTimeout(this.#noticeTimer);
    this.#audio.forEach((a) => a?.dispose());
  }

  tell(message: string, opts: { ms?: number; action?: { label: string; run: () => void } } = {}) {
    this.notice = message;
    this.noticeAction = opts.action ?? null;
    clearTimeout(this.#noticeTimer);
    this.#noticeTimer = setTimeout(() => {
      this.notice = "";
      this.noticeAction = null;
    }, opts.ms ?? NOTICE_MS);
  }

  colorIndex(path: string) {
    return Math.max(0, this.sourceOrder.indexOf(path));
  }

  // ---- files ---------------------------------------------------------------------------------
  #probe(path: string): Promise<MediaInfo> {
    let hit = this.#metaCache.get(path);
    if (!hit) {
      hit = api.editProbe(path);
      this.#metaCache.set(path, hit);
      hit.catch(() => this.#metaCache.delete(path));
    }
    return hit;
  }

  #remember(meta: MediaInfo) {
    if (this.metas[meta.path] !== meta) this.metas = { ...this.metas, [meta.path]: meta };
    if (!this.sourceOrder.includes(meta.path)) this.sourceOrder = [...this.sourceOrder, meta.path];
  }

  /** Appends one full-length piece per file, in the order given. */
  async addFiles(paths: string[]) {
    const wanted = paths.filter((p) => p);
    if (!wanted.length) return;
    this.loading = true;
    const fresh: Piece[] = [];
    const failures: string[] = [];
    for (const path of wanted) {
      try {
        const meta = await this.#probe(path);
        if (meta.total_frames < 2) throw new Error("This file has no playable video.");
        this.#remember(meta);
        if (this.broken.includes(meta.path)) this.broken = this.broken.filter((b) => b !== meta.path);
        fresh.push(fullPiece(meta.path, meta.total_frames, meta.fps));
      } catch (e) {
        failures.push(`${baseName(path)}: ${errorText(e)}`);
      }
    }
    this.loading = false;
    if (failures.length) this.error = `Can't open ${failures.join("; ")}`;
    if (!fresh.length) return;
    const first = this.pieces.length === 0;
    this.commit([...this.pieces, ...fresh].slice(0, 200), { seek: first });
    if (first) {
      this.time = 0;
      // The recorder's combined "Mix" track doubles every other track, so it starts muted.
      for (const t of this.trackList) if (t.title.toLowerCase() === "mix" && !t.mute) this.setMute(t.position, true);
    }
    this.tell(fresh.length === 1 ? `Added ${baseName(fresh[0].path)}` : `Added ${fresh.length} clips`);
  }

  async #restore() {
    const raw = readSaved();
    const saved = Array.isArray(raw?.pieces) ? (raw.pieces as Record<string, unknown>[]) : [];
    const paths = [...new Set(saved.map((p) => p?.path).filter((p): p is string => typeof p === "string"))];
    if (!paths.length) return;
    this.loading = true;
    try {
      const allowed = await api.editAllow(paths);
      const byNorm = new Map(allowed.map((a) => [normPath(a), a]));
      const metas = new Map<string, MediaInfo>();
      for (const savedPath of paths) {
        const plain = byNorm.get(normPath(savedPath));
        if (!plain) continue;
        try {
          const meta = await this.#probe(plain);
          if (meta.total_frames >= 2) metas.set(normPath(savedPath), meta);
        } catch {
          /* the file is gone or unreadable: its pieces are dropped below */
        }
      }
      const remapped = saved.map((p) => {
        const meta = typeof p?.path === "string" ? metas.get(normPath(p.path)) : undefined;
        return meta ? { ...p, path: meta.path } : p;
      });
      const byPath = new Map([...metas.values()].map((m) => [m.path, m]));
      const pieces = sanitize(remapped, (path) => {
        const m = byPath.get(path);
        return m ? { frames: m.total_frames, fps: m.fps } : undefined;
      });
      for (const m of new Set(pieces.map((p) => byPath.get(p.path)!))) this.#remember(m);
      this.tracks = sanitizeTracks(raw?.tracks);
      this.pieces = pieces;
      this.time = 0;
      this.#afterEdit(true);
      if (pieces.length < saved.length) {
        const gone = saved.length - pieces.length;
        this.tell(`Restored ${pieces.length} of ${saved.length} pieces. ${gone === 1 ? "A source file is" : "Some source files are"} gone.`);
      } else if (pieces.length) {
        this.tell(`Restored your last project (${pieces.length} ${pieces.length === 1 ? "piece" : "pieces"}).`);
      }
    } catch (e) {
      this.error = `Couldn't restore the last project: ${errorText(e)}`;
    } finally {
      this.loading = false;
    }
  }

  // ---- edits ---------------------------------------------------------------------------------
  /** Replaces the piece list. `record` pushes an undo step; `seek` re-shows the frame under the playhead. */
  commit(next: Piece[], opts: { record?: boolean; seek?: boolean } = {}) {
    if (next === this.pieces) return false;
    this.#coalesce.key = "";
    if (opts.record !== false) {
      this.#history.record(this.pieces);
      this.historyVersion++;
    }
    this.pieces = next;
    this.#afterEdit(opts.seek !== false);
    return true;
  }

  #afterEdit(seek: boolean, show = true) {
    for (const p of this.pieces) if (!this.sourceOrder.includes(p.path)) this.sourceOrder = [...this.sourceOrder, p.path];
    const fitted = fitTracks(this.tracks, this.trackList.length ? this.trackList.length : this.#audioCount());
    // Same content keeps the same array, so autosave and the export panel are not woken for nothing.
    if (JSON.stringify(fitted) !== JSON.stringify(this.tracks)) this.tracks = fitted;
    this.#clearBoundary();
    if (this.picked && !this.selection) this.picked = null;
    if (this.exportPhase !== "running" && this.exportPhase !== "idle") this.exportPhase = "idle";
    this.#applyMix();
    this.#scheduleLeads();
    this.#loadWaves();
    if (!this.pieces.length) {
      this.pause();
      this.time = 0;
      this.#clearVideos();
      return;
    }
    this.time = Math.min(this.time, this.total);
    if (!show) return; // the caller shows its own frame
    if (seek || !this.playing) this.#apply(this.time);
    else {
      this.#playIndex = this.loc?.index ?? 0;
      this.#preloadNext();
    }
  }

  #audioCount() {
    return [...new Set(this.pieces.map((p) => p.path))].reduce((n, p) => Math.max(n, this.metas[p]?.audio.length ?? 0), 0);
  }

  undo() {
    this.#restoreFrom(this.#history.undo(this.pieces), "Undid the last edit");
  }
  redo() {
    this.#restoreFrom(this.#history.redo(this.pieces), "Redid the edit");
  }
  #restoreFrom(prev: Piece[] | null, message: string) {
    if (!prev) return;
    this.#coalesce.key = "";
    this.pieces = prev;
    this.historyVersion++;
    this.tell(message);
    this.#afterEdit(true);
  }

  /** `S`: cuts the picked track at the playhead, or the whole piece (every track) when none is. */
  splitAtPlayhead() {
    if (this.picked) return this.#splitPickedLane(this.picked.position);
    const r = split(this.pieces, this.time, newPieceId());
    if (!r) return this.tell("Nothing to cut here: move the playhead inside a piece.");
    this.commit(r.pieces, { seek: false });
  }

  /**
   * `Del`: deletes the picked audio clip, else removes the piece under the playhead (the playhead
   * goes to the start of the next one).
   */
  removeCurrent() {
    if (this.picked) return this.#patchPicked({ state: "removed" });
    const p = this.current;
    if (p) this.removePiece(p.id);
  }
  removePiece(id: string) {
    const at = this.pieces.findIndex((p) => p.id === id);
    if (at === -1) return;
    const keepTime = this.spans[at].start;
    const r = remove(this.pieces, id);
    this.pause();
    this.time = keepTime;
    this.commit(r.pieces);
  }

  /** `Shift+Del`: removes everything except the current piece. */
  keepOnlyCurrent() {
    const p = this.current;
    if (!p || this.pieces.length < 2) return;
    this.pause();
    this.time = 0;
    this.commit(keepOnly(this.pieces, p.id, p.inFrame, p.outFrame));
    this.tell("Kept only this piece. Ctrl+Z brings the rest back.");
  }

  // ---- audio lanes ---------------------------------------------------------------------------
  /** Picks the clip of track `position` in piece `pieceId` that holds source frame `frame`. */
  pickClip(pieceId: string, position: number, frame: number) {
    const p = this.pieces.find((x) => x.id === pieceId);
    this.picked = p && clipAt(p, position, frame) ? { pieceId, position, frame } : null;
  }
  /** Number keys and lane headers: picks track `position` under the playhead. */
  pickLane(position: number) {
    const p = this.current;
    if (!p) return;
    if (position >= (this.metas[p.path]?.audio.length ?? 0)) return this.tell("This piece has no such audio track.");
    this.pickClip(p.id, position, this.frame);
  }
  clearPick() {
    this.picked = null;
  }

  #splitPickedLane(position: number) {
    const p = this.current;
    if (!p) return;
    const frame = this.frame;
    if (!this.commit(splitLane(this.pieces, p.id, position, frame), { seek: false })) {
      return this.tell("Nothing to cut here: move the playhead inside an audio clip.");
    }
    this.picked = { pieceId: p.id, position, frame };
  }

  #patchPicked(patch: ClipPatch) {
    const s = this.selection;
    if (!s) return this.clearPick();
    this.commit(patchClip(this.pieces, s.pieceId, s.position, s.frame, patch), { seek: false });
  }

  /** `M`: mutes or unmutes the picked clip; with none picked, all audio of the current piece. */
  toggleMute() {
    const s = this.selection;
    if (s) return this.#patchPicked({ state: s.clip.state === "on" ? "mute" : "on" });
    const p = this.current;
    const count = p ? (this.metas[p.path]?.audio.length ?? 0) : 0;
    if (!p || !count) return this.tell("This piece has no audio.");
    this.commit(toggleMutePiece(this.pieces, p.id, [...Array(count).keys()]), { seek: false });
  }
  /** Brings a muted or deleted clip back. */
  restoreClip() {
    this.#patchPicked({ state: "on" });
  }

  /** Volume of the picked clip. A run of slider moves is one undo step. */
  setClipVolume(volume: number) {
    const s = this.selection;
    if (!s) return;
    const next = patchClip(this.pieces, s.pieceId, s.position, s.frame, { volume });
    const key = `${s.pieceId}|${s.position}|${s.clip.start}`;
    const now = performance.now();
    const joined = this.#coalesce.key === key && now - this.#coalesce.at < COALESCE_MS;
    if (this.commit(next, { seek: false, record: !joined })) this.#coalesce = { key, at: now };
  }

  /** `I`: the current piece starts at the playhead. The playhead stays on its first frame. */
  trimInToPlayhead() {
    const p = this.current;
    if (!p) return;
    const f = this.frame;
    if (f === p.inFrame) return;
    this.pause();
    this.time = this.spans[this.index].start;
    this.commit(trimEdge(this.pieces, p.id, "in", f, this.#sourceFrames(p)));
  }

  /** `O`: the current piece ends on the frame under the playhead (that frame is kept). */
  trimOutToPlayhead() {
    const p = this.current;
    if (!p) return;
    if (this.frame + 1 >= p.outFrame) return;
    this.pause();
    this.commit(trimEdge(this.pieces, p.id, "out", this.frame + 1, this.#sourceFrames(p)));
  }

  #sourceFrames(p: Piece) {
    return this.metas[p.path]?.total_frames ?? p.outFrame;
  }

  /** `Alt+←/→`: moves the current piece one place earlier or later, the playhead going with it. */
  moveCurrent(dir: -1 | 1) {
    const at = this.index;
    if (at < 0) return;
    this.reorder(at, at + dir);
  }

  /** Moves a piece to another slot (drag in the piece strip). The playhead follows the moved piece when it was on it. */
  reorder(from: number, to: number) {
    const moved = this.pieces[from];
    if (!moved) return;
    const next = move(this.pieces, from, to);
    if (next === this.pieces) return;
    const follow = this.index === from;
    const offset = this.loc?.offset ?? 0;
    this.pause();
    this.commit(next, { seek: false });
    if (follow) {
      const now = this.pieces.findIndex((p) => p.id === moved.id);
      this.time = this.spans[now].start + offset;
    }
    this.#apply(this.time);
  }

  /** Trimming by dragging an edge: one undo step for the whole drag. */
  dragBegin() {
    this.#dragBase = this.pieces;
  }
  dragEnd() {
    const base = this.#dragBase;
    this.#dragBase = null;
    if (base && base !== this.pieces) {
      this.#history.record(base);
      this.historyVersion++;
    }
  }
  /** Moves an edge during a drag, showing the frame at that edge. */
  trimEdgeLive(id: string, edge: "in" | "out", frame: number) {
    const at = this.pieces.findIndex((p) => p.id === id);
    if (at === -1) return;
    const p = this.pieces[at];
    const next = trimEdge(this.pieces, id, edge, frame, this.#sourceFrames(p));
    if (next !== this.pieces) {
      this.pieces = next;
      this.#afterEdit(false, false);
    }
    const q = this.pieces[at];
    this.#applyFrame(at, edge === "in" ? q.inFrame : q.outFrame - 1);
  }
  /** Keyboard trim of one edge by whole frames (an undo step each). */
  trimEdgeBy(id: string, edge: "in" | "out", delta: number) {
    const p = this.pieces.find((x) => x.id === id);
    if (!p) return;
    const at = this.pieces.indexOf(p);
    this.pause();
    const target = (edge === "in" ? p.inFrame : p.outFrame) + delta;
    if (this.commit(trimEdge(this.pieces, id, edge, target, this.#sourceFrames(p)), { seek: false })) {
      const q = this.pieces[at];
      this.#applyFrame(at, edge === "in" ? q.inFrame : q.outFrame - 1);
    }
  }

  // ---- video slots ---------------------------------------------------------------------------
  attachVideo(i: 0 | 1, el: HTMLVideoElement | null) {
    this.videos[i]?.cancelVideoFrameCallback(this.#frameCallbacks[i]);
    this.videos[i] = el;
    if (!el) return;
    const tick = (_now: number, md: VideoFrameCallbackMetadata) => {
      this.#tick(i, md);
      this.#frameCallbacks[i] = el.requestVideoFrameCallback(tick);
    };
    this.#frameCallbacks[i] = el.requestVideoFrameCallback(tick);
    if (this.slots[i].path) void this.#buildAudio(i);
  }

  #loadSlot(i: number, path: string) {
    if (this.slots[i].path === path) return;
    this.#ready[i] = false;
    this.#want[i] = null;
    this.#queued[i] = null;
    this.#disposeAudio(i);
    const next: [Slot, Slot] = [this.slots[0], this.slots[1]];
    next[i] = { path, src: mediaUrl(path) };
    this.slots = next;
    void this.#buildAudio(i as 0 | 1);
  }

  #clearVideos() {
    this.#cancelPresent();
    for (const i of [0, 1] as const) {
      this.#ready[i] = false;
      this.#want[i] = null;
      this.#queued[i] = null;
      this.#disposeAudio(i);
      const v = this.videos[i];
      if (v) {
        v.pause();
        // Dropping the src alone leaves the last decoded frame on screen; load() clears it.
        v.removeAttribute("src");
        v.load();
      }
    }
    this.slots = [EMPTY_SLOT, EMPTY_SLOT];
    this.#preKey = "";
  }

  /**
   * One seek at a time per slot, newest wins. Setting currentTime during a seek restarts the decoder,
   * so a fast drag would throw every frame away before it could be shown.
   */
  #seekSlot(i: number, seconds: number) {
    const v = this.videos[i];
    if (!this.#ready[i] || !v) {
      this.#want[i] = seconds;
      return;
    }
    if (Math.abs(v.currentTime - seconds) < SAME_TIME) {
      this.#queued[i] = null; // already there, or on the way there
      return;
    }
    if (v.seeking && performance.now() - this.#seekAt[i] < SEEK_STUCK_MS) this.#queued[i] = seconds;
    else this.#seekNow(i, seconds);
  }

  #seekNow(i: number, seconds: number) {
    const v = this.videos[i];
    if (!v) return;
    this.#queued[i] = null;
    this.#seekAt[i] = performance.now();
    v.currentTime = seconds;
  }

  /** <video> loadedmetadata: the slot can be seeked now. */
  slotLoaded(i: 0 | 1) {
    this.#ready[i] = true;
    const want = this.#want[i];
    if (want !== null) {
      this.#want[i] = null;
      this.#seekNow(i, want);
    }
  }

  slotSeeked(i: 0 | 1) {
    const queued = this.#queued[i];
    if (queued !== null) this.#seekNow(i, queued);
    if (this.#presenting === i) this.#present(i);
  }

  slotPaused(i: 0 | 1) {
    // The slot we just swapped away from pauses too; only the active one matters.
    if (i !== this.active || !this.playing || this.shuttle < 0 || this.#boundaryTimer) return;
    if (this.videos[i]?.ended) return;
    this.playing = false;
  }

  slotEnded(i: 0 | 1) {
    // A source's video can end a little before its container length says; move on, don't stop.
    if (i === this.active && this.playing) {
      this.#clearBoundary();
      this.#advance();
    }
  }

  // Recordings often end their video a few frames before the container length (audio runs on),
  // so the boundary frame never arrives and the element just waits. If playback stops moving
  // within a second of the piece's end, treat the piece as finished.
  #stallTimer: ReturnType<typeof setInterval> | undefined;
  #stallAt = -1;
  #stallSince = 0;

  #watchStall() {
    clearInterval(this.#stallTimer);
    this.#stallAt = -1;
    this.#stallTimer = setInterval(() => this.#checkStall(), 250);
  }

  #stopStallWatch() {
    clearInterval(this.#stallTimer);
    this.#stallTimer = undefined;
  }

  #checkStall() {
    const v = this.videos[this.active];
    const p = this.pieces[this.#playIndex];
    if (!this.playing || this.shuttle < 0 || this.#presenting !== null || !v || !p) {
      this.#stallAt = -1;
      return;
    }
    const now = performance.now();
    if (v.currentTime !== this.#stallAt) {
      this.#stallAt = v.currentTime;
      this.#stallSince = now;
      return;
    }
    if (now - this.#stallSince > 600 && p.outFrame / p.fps - v.currentTime < 1) {
      this.#stallSince = now;
      this.#clearBoundary();
      this.#advance();
    }
  }

  /** The <video> could not decode the file. Never decided up front: canPlayType lies for MKV. */
  slotFailed(i: 0 | 1) {
    const path = this.slots[i].path;
    if (!path) return;
    if (!this.broken.includes(path)) this.broken = [...this.broken, path];
    // The viewer's overlay explains it (it is shown whenever the piece under the playhead is broken).
    if (i === this.active || this.#presenting === i) {
      this.pause();
      this.#cancelPresent();
    }
  }

  #presentWhenSeeked(i: number) {
    this.#presenting = i;
    clearTimeout(this.#presentTimer);
    this.#presentTimer = setTimeout(() => this.#present(i), PRESENT_FALLBACK_MS);
  }
  #cancelPresent() {
    this.#presenting = null;
    clearTimeout(this.#presentTimer);
  }
  /** Brings a seeked slot on screen and hands playback over to it. */
  #present(i: number) {
    if (this.#presenting !== i) return;
    this.#cancelPresent();
    const old = this.active;
    this.active = i as 0 | 1;
    this.#applyMix();
    if (old !== i) this.videos[old]?.pause();
    if (this.playing && this.shuttle >= 0) {
      const v = this.videos[i];
      if (v) {
        v.playbackRate = this.shuttle > 0 ? this.shuttle : 1;
        void v.play().catch(() => (this.playing = false));
      }
      this.#preloadNext();
    }
  }

  /** Shows source frame `frame` of piece `i` and puts the playhead on it. */
  #applyFrame(i: number, frame: number) {
    const p = this.pieces[i];
    if (!p) return;
    const f = clamp(frame, p.inFrame, p.outFrame - 1);
    this.time = programTimeOfFrame(this.pieces, i, f);
    this.#playIndex = i;
    this.#clearBoundary();
    this.#applyMix(this.slots[this.active].path === p.path ? this.active : 1 - this.active, p, f);
    const want = seekTimeForFrame(f, p.fps);
    if (this.slots[this.active].path === p.path) {
      this.#cancelPresent();
      this.#seekSlot(this.active, want);
      return;
    }
    this.#showOther(1 - this.active, p.path, want);
  }

  /** Brings `path` at `seconds` on screen through the hidden slot `i`. */
  #showOther(i: number, path: string, seconds: number) {
    this.#loadSlot(i, path);
    this.#seekSlot(i, seconds);
    this.#presentWhenSeeked(i);
    // A slot already resting on that frame fires no `seeked`: show it now.
    const v = this.videos[i];
    if (this.#ready[i] && v && !v.seeking && v.readyState >= 2) this.#present(i);
  }

  /** Puts the playhead on program time `t` (snapped to a frame) and shows that frame. */
  #apply(t: number) {
    const at = locate(this.pieces, t);
    if (!at) return;
    this.#applyFrame(at.index, sourceFrameAt(this.pieces[at.index], at.offset));
  }

  // ---- playback ------------------------------------------------------------------------------
  #tick(i: number, md: VideoFrameCallbackMetadata) {
    if (i !== this.active || !this.playing || this.shuttle < 0 || this.#presenting !== null) return;
    if (this.#queued[i] !== null || this.videos[i]?.seeking) return; // a frame from before the jump
    let idx = this.#playIndex;
    let p = this.pieces[idx];
    if (!p) return;
    const frame = Math.round(md.mediaTime * p.fps);
    // A split carries on in the same source: just move on to the next piece, no seek.
    while (idx + 1 < this.pieces.length && frame >= p.outFrame && isContinuation(p, this.pieces[idx + 1])) {
      idx++;
      p = this.pieces[idx];
    }
    this.#playIndex = idx;
    this.time = programTimeOfFrame(this.pieces, idx, frame);
    this.#applyMix(i, p, frame);
    const next = this.pieces[idx + 1];
    if (frame >= p.outFrame - 1 && !this.#boundaryTimer && !(next && isContinuation(p, next))) {
      const rate = this.videos[i]?.playbackRate || 1;
      const ms = Math.max(0, ((p.outFrame / p.fps - md.mediaTime) / rate) * 1000 - 3);
      this.#boundaryTimer = setTimeout(() => {
        this.#boundaryTimer = undefined;
        this.#advance();
      }, ms);
    }
  }

  #clearBoundary() {
    clearTimeout(this.#boundaryTimer);
    this.#boundaryTimer = undefined;
  }

  #advance() {
    if (!this.playing) return;
    const next = this.#playIndex + 1;
    if (next >= this.pieces.length) return this.#finish();
    this.#enter(next);
  }

  /** The end of the timeline: stop on the last frame. */
  #finish() {
    this.pause();
    if (this.pieces.length) this.#applyFrame(this.pieces.length - 1, this.pieces[this.pieces.length - 1].outFrame - 1);
  }

  /** Playback crosses into piece `n`: seek within the same source, else swap to the preloaded slot. */
  #enter(n: number) {
    const cur = this.pieces[this.#playIndex];
    const p = this.pieces[n];
    this.#playIndex = n;
    this.time = this.spans[n].start;
    if (this.broken.includes(p.path)) {
      this.pause();
      return;
    }
    if (isContinuation(cur, p)) return;
    const want = seekTimeForFrame(p.inFrame, p.fps);
    // The new piece's clips may be muted: set the gains before it is heard.
    this.#applyMix(this.slots[this.active].path === p.path ? this.active : 1 - this.active, p, p.inFrame);
    if (this.slots[this.active].path === p.path) {
      this.#seekNow(this.active, want);
      this.#preloadNext();
      return;
    }
    const other = 1 - this.active;
    const v = this.videos[other];
    const ready = this.slots[other].path === p.path && this.#ready[other] && !!v && v.readyState >= 2 && !v.seeking && this.#preKey === leadKey(p);
    if (ready && v) {
      v.playbackRate = this.shuttle > 0 ? this.shuttle : 1;
      void v.play().catch(() => (this.playing = false));
      this.videos[this.active]?.pause();
      this.active = other as 0 | 1;
      this.#preloadNext();
    } else {
      this.#showOther(other, p.path, want);
    }
  }

  /** Warms the inactive slot with the next piece when it comes from another source. */
  #preloadNext() {
    if (this.#presenting !== null) return;
    const cur = this.pieces[this.#playIndex];
    const next = this.pieces[this.#playIndex + 1];
    if (!cur || !next || isContinuation(cur, next) || next.path === this.slots[this.active].path) return;
    const other = 1 - this.active;
    this.#loadSlot(other, next.path);
    this.#seekSlot(other, seekTimeForFrame(next.inFrame, next.fps));
    this.#preKey = leadKey(next);
  }

  play() {
    if (!this.pieces.length) return;
    this.#stopReverse();
    if (this.time >= this.total - 0.5 / this.fps) this.#apply(0);
    else if (this.#presenting === null) this.#apply(this.time);
    const rate = this.shuttle > 0 ? this.shuttle : 1;
    this.shuttle = this.shuttle > 0 ? this.shuttle : 0;
    this.playing = true;
    const v = this.videos[this.#presenting ?? this.active];
    if (v) {
      v.playbackRate = rate;
      void v.play().catch(() => (this.playing = false));
    }
    this.#preloadNext();
    this.#watchStall();
  }
  pause() {
    this.#stopStallWatch();
    this.#stopReverse();
    this.#clearBoundary();
    this.playing = false;
    this.shuttle = 0;
    for (const v of this.videos) {
      if (!v) continue;
      v.pause();
      v.playbackRate = 1;
    }
  }
  toggle() {
    if (this.playing) this.pause();
    else {
      this.shuttle = 0;
      this.play();
    }
  }

  /** L: forward at 1x, then 2x, then 4x. */
  shuttleForward() {
    if (!this.pieces.length) return;
    const next = this.shuttle > 0 ? SHUTTLE_STEPS[Math.min(SHUTTLE_STEPS.indexOf(this.shuttle) + 1, SHUTTLE_STEPS.length - 1)] : 1;
    this.#stopReverse();
    this.shuttle = next;
    this.play();
  }
  /** J: backwards at 1x, 2x, 4x. Negative playbackRate is unsupported, so it steps the program time. */
  shuttleBackward() {
    if (!this.pieces.length) return;
    const mag = this.shuttle < 0 ? SHUTTLE_STEPS[Math.min(SHUTTLE_STEPS.indexOf(-this.shuttle) + 1, SHUTTLE_STEPS.length - 1)] : 1;
    for (const v of this.videos) v?.pause();
    this.#stopReverse();
    this.#clearBoundary();
    this.shuttle = -mag;
    this.playing = true;
    this.#rev = this.time;
    let last = performance.now();
    this.#reverseTimer = setInterval(() => {
      const now = performance.now();
      this.#rev = Math.max(0, this.#rev - mag * ((now - last) / 1000));
      last = now;
      this.#apply(this.#rev);
      if (this.#rev <= 0) this.pause();
    }, REVERSE_TICK_MS);
  }
  #stopReverse() {
    if (this.#reverseTimer !== undefined) clearInterval(this.#reverseTimer);
    this.#reverseTimer = undefined;
  }

  // ---- navigation ----------------------------------------------------------------------------
  seekTime(t: number) {
    if (!this.pieces.length) return;
    this.#apply(clamp(t, 0, this.total));
  }
  /** Moves by whole frames of the current piece, carrying over piece boundaries. */
  step(delta: number) {
    this.pause();
    if (!this.pieces.length || !delta) return;
    let i = Math.max(0, this.index);
    let f = this.frame + Math.round(delta);
    const last = this.pieces.length - 1;
    while (f >= this.pieces[i].outFrame) {
      if (i === last) {
        f = this.pieces[i].outFrame - 1;
        break;
      }
      const over = f - this.pieces[i].outFrame;
      i++;
      f = this.pieces[i].inFrame + over;
    }
    while (f < this.pieces[i].inFrame) {
      if (i === 0) {
        f = this.pieces[i].inFrame;
        break;
      }
      const under = this.pieces[i].inFrame - f;
      i--;
      f = this.pieces[i].outFrame - under;
    }
    this.#applyFrame(i, f);
  }
  /** Moves by seconds (rounded to frames of the current piece). */
  nudgeSeconds(seconds: number) {
    this.step(Math.round(seconds * this.fps) || Math.sign(seconds));
  }
  seekStart() {
    this.pause();
    this.seekTime(0);
  }
  seekEnd() {
    this.pause();
    if (this.pieces.length) this.#applyFrame(this.pieces.length - 1, this.pieces[this.pieces.length - 1].outFrame - 1);
  }
  prevBoundary() {
    this.pause();
    const b = boundaryBefore(this.pieces, this.time, 0.5 / this.fps);
    this.seekTime(b ?? 0);
  }
  nextBoundary() {
    this.pause();
    const b = boundaryAfter(this.pieces, this.time, 0.5 / this.fps);
    if (b === null || b >= this.total - 1e-6) this.seekEnd();
    else this.seekTime(b);
  }
  jumpToPiece(i: number) {
    if (i < 0 || i >= this.pieces.length) return;
    this.clearPick();
    this.pause();
    this.seekTime(this.spans[i].start);
  }

  zoomIn() {
    this.zoom = Math.max(MIN_ZOOM_SECONDS, Math.min(this.zoom, Math.max(this.total, MIN_ZOOM_SECONDS)) / 2);
  }
  zoomOut() {
    const next = Math.min(this.zoom, Math.max(this.total, MIN_ZOOM_SECONDS)) * 2;
    this.zoom = next >= this.total ? Infinity : next;
  }
  zoomFit() {
    this.zoom = Infinity;
  }

  // ---- lead-in (lossless cuts start on a keyframe) --------------------------------------------
  #scheduleLeads() {
    clearTimeout(this.#leadTimer);
    this.#leadTimer = setTimeout(() => void this.#refreshLeads(), LEAD_IN_DEBOUNCE_MS);
  }

  async #refreshLeads() {
    if (this.#leadBusy) return this.#scheduleLeads();
    this.#leadBusy = true;
    try {
      const need = new Map<string, Piece>();
      for (const p of this.pieces) {
        const key = leadKey(p);
        if (p.inFrame <= 0) continue;
        if (this.leads[key] === undefined) need.set(key, p);
      }
      for (const [key, p] of need) {
        const t = p.inFrame / p.fps;
        let value: number;
        try {
          const keys = await api.editKeyframes(p.path, Math.max(0, t - LEAD_IN_LOOKBACK_SECONDS), t + 0.05);
          value = keyframeLeadIn(keys, t);
        } catch {
          value = -1;
        }
        this.leads = { ...this.leads, [key]: value };
      }
    } finally {
      this.#leadBusy = false;
    }
  }

  /** Seconds back to the keyframe a lossless cut at this piece's In would start on; null when unknown. */
  leadOf(p: Piece): number | null {
    if (p.inFrame <= 0) return 0;
    const v = this.leads[leadKey(p)];
    return v === undefined || v < 0 ? null : v;
  }

  // ---- waveforms -----------------------------------------------------------------------------
  /** One source after another, all of its tracks side by side: each lane fills as it is ready. */
  async #loadWaves() {
    const used = [...new Set(this.pieces.map((p) => p.path))].map((p) => this.metas[p]).filter((m): m is MediaInfo => !!m);
    for (const meta of used) {
      await Promise.all(
        meta.audio.map(async (_, position) => {
          const key = waveKey(meta.path, position);
          if (this.waves[key]) return;
          const wave = await loadWaveform(meta.path, meta.duration, position);
          if (!this.waves[key]) this.waves = { ...this.waves, [key]: wave ?? [] };
        }),
      );
    }
  }

  // ---- audio ---------------------------------------------------------------------------------
  #setAudioStatus(i: number, s: AudioStatus) {
    const next: [AudioStatus, AudioStatus] = [this.audioStatus[0], this.audioStatus[1]];
    next[i] = s;
    this.audioStatus = next;
  }

  #disposeAudio(i: number) {
    this.#audioToken[i]++;
    this.#audio[i]?.dispose();
    this.#audio[i] = null;
    this.#setAudioStatus(i, "none");
  }

  #tracksFor(path: string) {
    let hit = this.#audioFiles.get(path);
    if (!hit) {
      hit = api.editAudioTracks(path).catch(() => {
        this.#audioFiles.delete(path); // try again the next time this source is loaded
        return null;
      });
      this.#audioFiles.set(path, hit);
    }
    return hit;
  }

  /** (Re)builds the per-track mixer for the source in slot `i`. Runs whenever a slot's source changes. */
  async #buildAudio(i: 0 | 1) {
    const path = this.slots[i].path;
    const v = this.videos[i];
    if (!path || !v) return;
    const token = ++this.#audioToken[i];
    this.#audio[i]?.dispose();
    this.#audio[i] = null;
    const meta = this.metas[path];
    if (!meta || !meta.audio.length) {
      this.#setAudioStatus(i, "none");
      return;
    }
    v.muted = true; // never let the file's own mix leak while the tracks are prepared
    this.#setAudioStatus(i, "preparing");
    const files = await this.#tracksFor(path);
    if (token !== this.#audioToken[i] || this.videos[i] !== v) return;
    if (!files?.length) {
      v.muted = false;
      this.#setAudioStatus(i, "unavailable");
      return;
    }
    try {
      const audio = new PreviewAudio(v, files.map((f) => ({ position: f.position, url: mediaUrl(f.file) })));
      this.#audio[i] = audio;
      this.#setAudioStatus(i, "ready");
      // A new mixer starts wide open: set it for the piece this slot is about to show.
      if (this.current?.path === path) this.#applyMix(i, this.current, this.frame);
      else {
        const soon = this.pieces.slice(this.#playIndex).find((p) => p.path === path);
        if (soon) this.#applyMix(i, soon, soon.inFrame);
      }
    } catch {
      v.muted = false;
      this.#setAudioStatus(i, "unavailable");
    }
  }

  /**
   * Gains for slot `i`: the track's own mute and volume times the clip under source frame `frame` of
   * piece `p`. With no arguments, refreshes the slot on screen for the playhead.
   */
  #applyMix(i: number = this.active, p: Piece | null = this.current, frame: number = this.frame) {
    const audio = this.#audio[i];
    if (!audio || !p || this.slots[i].path !== p.path) return;
    audio.update((position) => {
      const t = this.tracks.find((x) => x.position === position);
      return t ? trackGain(t) * gainAt(p, position, frame) : 0;
    });
  }

  setMute(position: number, mute: boolean) {
    this.tracks = fitTracks(this.tracks, Math.max(this.trackList.length, position + 1)).map((t) => (t.position === position ? { ...t, mute } : t));
    this.#applyMix();
    this.#resetExport();
  }
  setVolume(position: number, volume: number) {
    this.tracks = fitTracks(this.tracks, Math.max(this.trackList.length, position + 1)).map((t) => (t.position === position ? { ...t, volume: clamp(Math.round(volume), 0, 200) } : t));
    this.#applyMix();
    this.#resetExport();
  }

  /** Live meter positions 0..1 by audio position for the source on screen. */
  levels(): Map<number, number> {
    return this.#audio[this.active]?.levels() ?? new Map();
  }

  // ---- export --------------------------------------------------------------------------------
  #resetExport() {
    if (this.exportPhase !== "running" && this.exportPhase !== "idle") this.exportPhase = "idle";
  }

  async startExport(req: ExportRequest) {
    if (this.exporting || !this.pieces.length) return;
    this.pause();
    this.exportPhase = "running";
    this.exportPercent = 0;
    this.exportSpeed = "";
    this.exportOutput = "";
    this.exportMessage = "";
    try {
      await api.editExport(req);
    } catch (e) {
      this.exportPhase = "failed";
      this.exportMessage = errorText(e);
    }
  }

  async cancelExport() {
    if (!this.exporting) return;
    try {
      await api.editCancel();
    } catch (e) {
      this.exportMessage = errorText(e);
    }
  }

  // ---- misc ----------------------------------------------------------------------------------
  /** Removes every piece of a source that can't be played. */
  removeSource(path: string) {
    this.pause();
    this.error = "";
    this.time = Math.min(this.time, this.total);
    this.commit(this.pieces.filter((p) => p.path !== path));
  }
}

/** The autosaved project from localStorage, or null when there is none or it is unreadable. */
function readSaved(): { pieces?: unknown; tracks?: unknown } | null {
  try {
    const text = localStorage.getItem(STORAGE_KEY);
    const parsed: unknown = text ? JSON.parse(text) : null;
    if (parsed && typeof parsed === "object" && (parsed as { v?: unknown }).v === 1) return parsed as { pieces?: unknown; tracks?: unknown };
  } catch {
    /* unreadable: start empty */
  }
  return null;
}

export const ed = new Editor();
