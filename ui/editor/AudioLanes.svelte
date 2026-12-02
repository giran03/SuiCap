<script lang="ts">
  // One lane per audio track under the video strip, on the same time window. Each piece's clips can
  // be clicked to pick them (then S cuts, M mutes, Del deletes); dragging scrubs like the strip above.
  // Waveforms are drawn on a canvas, which is cheap to redraw while the window follows the playhead;
  // the SVG on top holds the clips, their focus rings and the playhead.
  import { ed } from "./editor-state.svelte";
  import { clipsOf, type Clip } from "./lanes";
  import { sourceColor } from "./palette";
  import type { Piece } from "./pieces";
  import { clamp, formatTimecode } from "./time";
  import { sliceWave, waveKey } from "./waveform";
  import { showMenu } from "../menu-state.svelte";
  import { clipItems, trackItems } from "./menus";

  const LANE_H = 20;
  const GAP = 3;
  const BAR_PX = 2;

  let {
    width,
    pad,
    win,
    onseekstart,
    onseekmove,
    onseekend,
  }: {
    width: number;
    pad: number;
    win: [number, number];
    onseekstart: (e: PointerEvent) => void;
    onseekmove: (e: PointerEvent) => void;
    onseekend: () => void;
  } = $props();

  let canvas = $state<HTMLCanvasElement>();
  let svgEl = $state<SVGSVGElement>();

  const tracks = $derived(ed.trackList);
  const height = $derived(tracks.length * (LANE_H + GAP));
  const span = $derived(win[1] - win[0]);
  const stripX = (sec: number) => pad + ((sec - win[0]) / span) * (width - 2 * pad);
  const laneY = (row: number) => row * (LANE_H + GAP);

  interface Box {
    key: string;
    piece: Piece;
    position: number;
    row: number;
    clip: Clip;
    color: string;
    /** On-screen ends, and the source seconds they stand for. */
    x0: number;
    x1: number;
    from: number;
    to: number;
  }

  const boxes = $derived.by(() => {
    const out: Box[] = [];
    for (let i = 0; i < ed.pieces.length; i++) {
      const piece = ed.pieces[i];
      const at = ed.spans[i];
      if (at.end <= win[0] || at.start >= win[1]) continue;
      const count = ed.metas[piece.path]?.audio.length ?? 0;
      const color = sourceColor(ed.colorIndex(piece.path));
      for (let row = 0; row < tracks.length; row++) {
        const position = tracks[row].position;
        if (position >= count) continue;
        for (const clip of clipsOf(piece, position)) {
          const start = at.start + (clip.start - piece.inFrame) / piece.fps;
          const end = at.start + (clip.end - piece.inFrame) / piece.fps;
          const a = Math.max(start, win[0]);
          const b = Math.min(end, win[1]);
          if (b <= a) continue;
          const source = clip.start / piece.fps - start;
          out.push({ key: `${piece.id}|${position}|${clip.start}`, piece, position, row, clip, color, x0: stripX(a), x1: stripX(b), from: a + source, to: b + source });
        }
      }
    }
    return out;
  });

  const picked = (b: Box) => {
    const s = ed.selection;
    return !!s && s.pieceId === b.piece.id && s.position === b.position && s.clip.start === b.clip.start;
  };

  $effect(() => {
    const c = canvas;
    if (!c) return;
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(1, Math.round(width * dpr));
    const h = Math.max(1, Math.round(height * dpr));
    // Setting the size reallocates the bitmap, so only when it really changed.
    if (c.width !== w || c.height !== h) {
      c.width = w;
      c.height = h;
    }
    const g = c.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, width, height);
    for (const b of boxes) {
      const wave = ed.waves[waveKey(b.piece.path, b.position)];
      const meta = ed.metas[b.piece.path];
      const px = b.x1 - b.x0;
      if (!wave || !meta || px < BAR_PX || b.clip.state === "removed") continue;
      const bars = Math.floor(px / BAR_PX);
      const peaks = sliceWave(wave, meta.duration, b.from, b.to, bars);
      const muted = b.clip.state === "mute" || !!tracks[b.row]?.mute;
      const gain = muted ? 1 : b.clip.volume / 100;
      const mid = laneY(b.row) + LANE_H / 2;
      g.fillStyle = b.color;
      g.globalAlpha = muted ? 0.25 : 0.85;
      const step = px / bars;
      for (let k = 0; k < bars; k++) {
        const bh = clamp(Math.sqrt(peaks[k] * gain) * (LANE_H - 6), 1, LANE_H - 4);
        g.fillRect(b.x0 + k * step, mid - bh / 2, Math.max(1, step - 0.6), bh);
      }
    }
    g.globalAlpha = 1;
  });

  /** Picks the clip at the source frame under the pointer, then scrubs like the strip. */
  function down(b: Box, e: PointerEvent) {
    if (e.button !== 0) return;
    const x = e.clientX - (svgEl?.getBoundingClientRect().left ?? 0);
    const share = clamp((x - b.x0) / Math.max(1, b.x1 - b.x0), 0, 1);
    const frame = clamp(Math.floor((b.from + (b.to - b.from) * share) * b.piece.fps), b.clip.start, b.clip.end - 1);
    ed.pickClip(b.piece.id, b.position, frame);
    onseekstart(e);
    e.stopPropagation();
  }

  function boxKey(b: Box, e: KeyboardEvent) {
    // Not Space: a clicked clip keeps the focus, and Space must still play and pause.
    if (e.key !== "Enter") return;
    e.preventDefault();
    e.stopPropagation();
    ed.pickClip(b.piece.id, b.position, b.clip.start);
  }

  /** Program time under a pointer event on the lanes. */
  const timeAt = (e: MouseEvent) => {
    const x = e.clientX - (svgEl?.getBoundingClientRect().left ?? 0);
    return clamp(win[0] + ((x - pad) / Math.max(1, width - 2 * pad)) * span, 0, ed.total);
  };

  /** Right-click on a clip: the playhead goes there and the clip is picked, then its menu opens. */
  function clipMenu(b: Box, e: MouseEvent) {
    const x = e.clientX - (svgEl?.getBoundingClientRect().left ?? 0);
    const share = clamp((x - b.x0) / Math.max(1, b.x1 - b.x0), 0, 1);
    const frame = clamp(Math.floor((b.from + (b.to - b.from) * share) * b.piece.fps), b.clip.start, b.clip.end - 1);
    ed.pause();
    ed.seekTime(timeAt(e));
    ed.pickClip(b.piece.id, b.position, frame);
    showMenu(e, clipItems());
  }

  /** Right-click on an empty stretch of a lane: that track's menu. */
  function laneMenu(e: MouseEvent) {
    const y = e.clientY - (svgEl?.getBoundingClientRect().top ?? 0);
    const t = tracks[clamp(Math.floor(y / (LANE_H + GAP)), 0, tracks.length - 1)];
    if (!t) return;
    ed.pause();
    ed.clearPick();
    ed.seekTime(timeAt(e));
    showMenu(e, trackItems(t.position));
  }

  const stateWord =(c: Clip) => (c.state === "removed" ? "deleted" : c.state === "mute" ? "muted" : `${c.volume}%`);
</script>

<!-- Headers and lanes share one scroller, so they stay level when there are many tracks. -->
<div class="audio">
<ul class="heads" aria-label="Audio tracks">
  {#each tracks as t (t.position)}
    <li class:muted={t.mute} class:picked={ed.selection?.position === t.position} style:height="{LANE_H}px" oncontextmenu={(e) => showMenu(e, trackItems(t.position))}>
      <button class="name" title="Pick {t.title} under the playhead ({t.position + 1})" onclick={() => ed.pickLane(t.position)}>{t.title}</button>
      <button class="m" aria-pressed={t.mute} aria-label="Mute the whole {t.title} track" title={t.mute ? "Unmute track" : "Mute track"} onclick={() => ed.setMute(t.position, !t.mute)}>M</button>
    </li>
  {/each}
</ul>
<div class="lanes" style:height="{height}px">
  <canvas bind:this={canvas} style:width="{width}px" style:height="{height}px" aria-hidden="true"></canvas>
  <svg
    bind:this={svgEl}
    {width}
    {height}
    role="group"
    aria-label="Audio tracks: pick a clip to cut, mute or delete it"
    onpointerdown={(e) => {
      if (e.button !== 0) return;
      ed.clearPick();
      onseekstart(e);
    }}
    oncontextmenu={laneMenu}
    onpointermove={onseekmove}
    onpointerup={onseekend}
    onpointercancel={onseekend}
  >
    {#each tracks as t, row (t.position)}
      <rect x={pad} y={laneY(row)} width={Math.max(0, width - 2 * pad)} height={LANE_H} rx="5" class="lane" />
    {/each}
    {#each boxes as b (b.key)}
      {@const boxW = Math.max(1, b.x1 - b.x0 - 1)}
      <g
        class="clip {b.clip.state}"
        class:picked={picked(b)}
        style:--c={b.color}
        role="button"
        tabindex="-1"
        aria-pressed={picked(b)}
        aria-label="{tracks[b.row].title} clip at {formatTimecode(b.from)}, {stateWord(b.clip)}"
        onpointerdown={(e) => down(b, e)}
        oncontextmenu={(e) => clipMenu(b, e)}
        onkeydown={(e) => boxKey(b, e)}
      >
        <rect x={b.x0 + 0.5} y={laneY(b.row) + 0.5} width={boxW} height={LANE_H - 1} rx="4" />
        {#if boxW > 56 && (b.clip.state !== "on" || b.clip.volume !== 100)}
          <text x={b.x0 + 6} y={laneY(b.row) + 14}>{stateWord(b.clip)}</text>
        {:else if boxW > 120 && !ed.waves[waveKey(b.piece.path, b.position)]}
          <text class="wait" x={b.x0 + 6} y={laneY(b.row) + 14}>Reading waveform…</text>
        {/if}
      </g>
    {/each}
    {#if ed.pieces.length && ed.time >= win[0] && ed.time <= win[1]}
      <line x1={stripX(ed.time)} x2={stripX(ed.time)} y1="-6" y2={height - GAP} class="play" />
    {/if}
  </svg>
</div>
</div>

<style>
  .audio {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr);
    align-content: start;
    max-height: clamp(69px, 15vh, 180px);
    overflow: hidden auto;
  }
  /* Two lanes at a time on the smallest windows; the rest scroll. */
  @media (max-height: 720px) {
    .audio {
      max-height: 46px;
    }
  }
  .heads {
    display: flex;
    flex-direction: column;
    gap: 3px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .heads li {
    display: flex;
    flex: none;
    align-items: center;
    gap: 4px;
    padding: 0 2px 0 8px;
    border-radius: 6px;
    background: var(--surface-2);
  }
  .heads li.picked {
    box-shadow: inset 0 0 0 1.5px var(--text);
  }
  .heads button {
    border: 0;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .heads .name {
    flex: 1;
    min-width: 0;
    padding: 0;
    overflow: hidden;
    font-size: 11.5px;
    font-weight: 600;
    text-align: left;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .heads .name:hover {
    color: var(--text);
  }
  .heads .muted .name {
    color: var(--text-3);
    text-decoration: line-through;
  }
  .heads .m {
    flex: none;
    width: 22px;
    height: 16px;
    padding: 0;
    border-radius: 4px;
    font-size: 10.5px;
    font-weight: 700;
  }
  .heads .m:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .heads .m[aria-pressed="true"] {
    background: var(--rec-soft);
    color: var(--rec);
  }
  .lanes {
    position: relative;
    min-width: 0;
  }
  canvas,
  svg {
    position: absolute;
    top: 0;
    left: 0;
    display: block;
  }
  canvas {
    pointer-events: none;
  }
  svg {
    overflow: visible;
    cursor: crosshair;
  }
  .lane {
    fill: color-mix(in srgb, var(--text-3) 10%, transparent);
  }
  .clip rect {
    fill: color-mix(in srgb, var(--c) 14%, transparent);
    stroke: color-mix(in srgb, var(--c) 55%, transparent);
    stroke-width: 1;
    cursor: pointer;
  }
  .clip.mute rect {
    fill: color-mix(in srgb, var(--text-3) 14%, transparent);
    stroke: var(--text-3);
  }
  .clip.removed rect {
    fill: transparent;
    stroke: var(--text-3);
    stroke-dasharray: 4 4;
    opacity: 0.6;
  }
  .clip.picked rect {
    stroke: var(--text);
    stroke-width: 2;
    stroke-dasharray: none;
    opacity: 1;
  }
  .clip.removed.picked rect {
    stroke-dasharray: 4 4;
  }
  .clip:focus {
    outline: none;
  }
  .clip:focus-visible rect {
    stroke: var(--focus);
    stroke-width: 2;
  }
  text {
    font: 600 10px var(--font);
    fill: var(--text);
    pointer-events: none;
    paint-order: stroke;
    stroke: var(--surface-solid);
    stroke-width: 3;
  }
  text.wait {
    fill: var(--text-3);
    font-weight: 500;
  }
  .play {
    stroke: var(--rec);
    stroke-width: 1.6;
    pointer-events: none;
  }
</style>
