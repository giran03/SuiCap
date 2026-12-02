// The editor's right-click menus. Each function lists what makes sense for the thing under the
// pointer; the page-wide menu (ContextMenu.svelte) draws it. Items name their keyboard shortcut
// when they have one, so the menus also teach the keys.
import { copyText, type MenuItem } from "../menu-state.svelte";
import { baseName, ed } from "./editor-state.svelte";

const SEP: MenuItem = { separator: true };

export function historyItems(): MenuItem[] {
  return [
    { label: "Undo", hint: "Ctrl+Z", disabled: !ed.canUndo, run: () => ed.undo() },
    { label: "Redo", hint: "Ctrl+Y", disabled: !ed.canRedo, run: () => ed.redo() },
  ];
}

export function zoomItems(): MenuItem[] {
  const none = !ed.pieces.length;
  return [
    { label: "Zoom in", hint: "+", disabled: none, run: () => ed.zoomIn() },
    { label: "Zoom out", hint: "−", disabled: none, run: () => ed.zoomOut() },
    { label: "Fit all pieces", hint: "\\", disabled: none, run: () => ed.zoomFit() },
  ];
}

export function playbackItems(): MenuItem[] {
  const none = !ed.pieces.length;
  return [
    { label: ed.playing ? "Pause" : "Play", hint: "Space", disabled: none, run: () => ed.toggle() },
    { label: "Previous cut", hint: "↑", disabled: none, run: () => ed.prevBoundary() },
    { label: "Next cut", hint: "↓", disabled: none, run: () => ed.nextBoundary() },
  ];
}

/** Cutting and trimming at the playhead. The caller has put the playhead where the pointer is. */
export function cutItems(): MenuItem[] {
  const p = ed.current;
  const none = !p;
  return [
    { label: ed.picked ? "Split this track here" : "Split here", hint: "S", disabled: none, run: () => ed.splitAtPlayhead() },
    { label: "Start the piece here", hint: "I", disabled: none || ed.frame === p?.inFrame, run: () => ed.trimInToPlayhead() },
    { label: "End the piece here", hint: "O", disabled: none || ed.frame + 1 >= (p?.outFrame ?? 0), run: () => ed.trimOutToPlayhead() },
    { label: "Remove this piece", hint: "Del", danger: true, disabled: none, run: () => (ed.clearPick(), ed.removeCurrent()) },
    { label: "Keep only this piece", hint: "Shift+Del", disabled: none || ed.pieces.length < 2, run: () => (ed.clearPick(), ed.keepOnlyCurrent()) },
  ];
}

/** Menu of the video strip, the overview and the preview. */
export function timelineMenu(opts: { onadd?: () => void } = {}): MenuItem[] {
  return [
    ...playbackItems(),
    SEP,
    ...cutItems(),
    SEP,
    ...historyItems(),
    SEP,
    ...zoomItems(),
    ...(opts.onadd ? [SEP, { label: "Add a clip…", run: opts.onadd } as MenuItem] : []),
  ];
}

const VOLUMES = [150, 100, 75, 50, 25];

/** One audio track: mute, solo, level, and cutting it alone. */
export function trackItems(position: number): MenuItem[] {
  const t = ed.trackList.find((x) => x.position === position);
  if (!t) return [];
  const others = ed.trackList.filter((x) => x.position !== position);
  const solo = !t.mute && others.length > 0 && others.every((x) => x.mute);
  const has = ed.current ? position < (ed.metas[ed.current.path]?.audio.length ?? 0) : false;
  return [
    { header: t.title },
    { label: t.mute ? "Unmute track" : "Mute track", run: () => ed.setMute(position, !t.mute) },
    {
      label: "Solo",
      checked: solo,
      disabled: others.length === 0,
      run: () => {
        for (const x of ed.trackList) ed.setMute(x.position, solo ? false : x.position !== position);
      },
    },
    { label: "Unmute all tracks", disabled: !ed.trackList.some((x) => x.mute), run: () => ed.trackList.forEach((x) => x.mute && ed.setMute(x.position, false)) },
    SEP,
    ...VOLUMES.map<MenuItem>((v) => ({ label: `Track volume ${v}%`, checked: t.volume === v, run: () => ed.setVolume(position, v) })),
    SEP,
    { label: "Pick the clip under the playhead", hint: position < 9 ? String(position + 1) : undefined, disabled: !has, run: () => ed.pickLane(position) },
    {
      label: "Split this track at the playhead",
      disabled: !has,
      run: () => {
        ed.pickLane(position);
        if (ed.picked) ed.splitAtPlayhead();
      },
    },
  ];
}

/** The picked audio clip, then its track. */
export function clipItems(): MenuItem[] {
  const s = ed.selection;
  if (!s) return [];
  const t = ed.trackList.find((x) => x.position === s.position);
  const gone = s.clip.state === "removed";
  return [
    { header: `${t?.title ?? `Track ${s.position + 1}`} clip` },
    { label: "Split here", hint: "S", run: () => ed.splitAtPlayhead() },
    gone
      ? { label: "Restore clip", run: () => ed.restoreClip() }
      : { label: s.clip.state === "mute" ? "Unmute clip" : "Mute clip", hint: "M", run: () => ed.toggleMute() },
    ...(gone ? [] : [{ label: "Delete clip", hint: "Del", danger: true, run: () => ed.removeCurrent() } as MenuItem]),
    ...(gone ? [] : [SEP, ...VOLUMES.map<MenuItem>((v) => ({ label: `Clip volume ${v}%`, checked: s.clip.state === "on" && s.clip.volume === v, run: () => ed.setClipVolume(v) }))]),
    SEP,
    { label: "Back to whole pieces", hint: "Esc", run: () => ed.clearPick() },
    SEP,
    ...trackItems(s.position),
  ];
}

/** A card in the piece strip. */
export function pieceItems(i: number, opts: { onadd?: () => void } = {}): MenuItem[] {
  const p = ed.pieces[i];
  if (!p) return [];
  return [
    { header: baseName(p.path) },
    { label: "Go to this piece", run: () => ed.jumpToPiece(i) },
    SEP,
    { label: "Move earlier", hint: "Alt+←", disabled: i === 0, run: () => ed.reorder(i, i - 1) },
    { label: "Move later", hint: "Alt+→", disabled: i === ed.pieces.length - 1, run: () => ed.reorder(i, i + 1) },
    SEP,
    {
      label: "Keep only this piece",
      disabled: ed.pieces.length < 2,
      run: () => {
        ed.clearPick();
        ed.jumpToPiece(i);
        ed.keepOnlyCurrent();
      },
    },
    { label: "Remove this piece", hint: "Del", danger: true, run: () => ed.removePiece(p.id) },
    SEP,
    { label: "Copy file path", run: () => copyText(p.path) },
    ...(opts.onadd ? [{ label: "Add a clip…", run: opts.onadd } as MenuItem] : []),
  ];
}

/** Empty space in the piece strip. */
export function stripItems(onadd: () => void): MenuItem[] {
  return [{ label: "Add a clip…", run: onadd }, SEP, ...historyItems()];
}
