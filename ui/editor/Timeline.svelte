<script lang="ts">
  // Timeline over program time (all pieces end to end). Top: an overview bar with each piece coloured
  // by its source and its waveform drawn inside; click or drag seeks. Below: a zoomed strip around the
  // playhead with piece blocks, draggable piece edges (trim), split markers and ghost ticks where
  // source material was removed. Everything the pointer can do has a key: see the edge handles
  // (arrow keys) and the shortcuts in Editor.svelte.
  import AudioLanes from "./AudioLanes.svelte";
  import { baseName, ed } from "./editor-state.svelte";
  import { isContinuation, pieceSeconds, removedAfter, removedBefore } from "./pieces";
  import { sourceColor } from "./palette";
  import { clamp, formatTimecode } from "./time";
  import { sliceWave, waveKey } from "./waveform";
  import { showMenu } from "../menu-state.svelte";
  import { timelineMenu } from "./menus";

  let { onadd }: { onadd?: () => void } = $props();

  const PAD = 10;
  const RULER_Y = 22;
  const BAND_Y = 30;
  const BAND_H = 40;
  const GHOST_Y = BAND_Y + BAND_H + 3;
  const STRIP_H = 86;
  const NEAR_PX = 44;
  const GHOST_MAX_PX = 96;
  const STEPS = [0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200];

  type Drag =
    | { kind: "sky" }
    | { kind: "play" }
    | { kind: "edge"; id: string; edge: "in" | "out"; t0: number; base: number; fps: number };

  /** Overview width, and the width of the zoomed strip (narrower: the lane headers sit beside it). */
  let skyW = $state(900);
  let w = $state(900);
  /** The audio lanes can be folded away to give the preview more height; remembered. */
  const LANES_KEY = "suicap.editor.lanes";
  let wantLanes = $state(localStorage.getItem(LANES_KEY) !== "off");
  const showLanes = $derived(wantLanes && ed.trackList.length > 0);
  function toggleLanes() {
    wantLanes = !wantLanes;
    localStorage.setItem(LANES_KEY, wantLanes ? "on" : "off");
    // With no lanes on screen there is nothing to see a picked clip on.
    if (!wantLanes) ed.clearPick();
  }
  let drag = $state<Drag | null>(null);
  let frozen = $state<[number, number] | null>(null);
  let hoverX = $state<number | null>(null);
  let focusedEdge = $state<string | null>(null);
  let skyEl = $state<HTMLDivElement>();
  let stripEl = $state<SVGSVGElement>();
  let canvas = $state<HTMLCanvasElement>();

  const total = $derived(Math.max(ed.total, 0.001));
  const live = $derived.by<[number, number]>(() => {
    const span = ed.viewSpan;
    if (span >= ed.total) return [0, Math.max(ed.total, 0.5)];
    const start = clamp(ed.time - span / 2, 0, ed.total - span);
    return [start, start + span];
  });
  const win = $derived(frozen ?? live);
  const span = $derived(win[1] - win[0]);
  const pps = $derived((w - 2 * PAD) / span);

  $effect(() => {
    if (ed.picked) wantLanes = true;
  });

  const pct = (sec: number) => `${clamp((sec / total) * 100, 0, 100)}%`;
  const stripX = (sec: number) => PAD + ((sec - win[0]) / span) * (w - 2 * PAD);
  const secFromX = (x: number) => win[0] + ((x - PAD) / (w - 2 * PAD)) * span;
  const visible = (x: number) => x >= PAD - 1 && x <= w - PAD + 1;

  function ticksFor(a: number, b: number) {
    const step = STEPS.find((s) => (b - a) / s <= 8) ?? STEPS[STEPS.length - 1];
    const out: { x: number; label: string }[] = [];
    for (let t = Math.ceil(a / step) * step; t <= b; t += step) out.push({ x: stripX(t), label: formatTimecode(t, step < 1 ? 1 : 0) });
    return out.map((o) => ({ ...o, key: o.label }));
  }
  const ticks = $derived(ticksFor(win[0], win[1]));

  const blocks = $derived(
    ed.pieces.map((p, i) => {
      const s = ed.spans[i];
      const meta = ed.metas[p.path];
      return {
        p,
        i,
        s,
        color: sourceColor(ed.colorIndex(p.path)),
        name: baseName(p.path),
        before: removedBefore(p) / p.fps,
        after: meta ? removedAfter(p, meta.total_frames) / p.fps : 0,
      };
    }),
  );
  // Only what depends on the zoomed window is recomputed as the playhead moves; `blocks` is not.
  const shown = $derived(blocks.map((b) => ({ ...b, x0: stripX(b.s.start), x1: stripX(b.s.end) })).filter((b) => b.x1 >= -4 && b.x0 <= w + 4));
  const splits = $derived(shown.filter((b) => b.i > 0 && isContinuation(ed.pieces[b.i - 1], b.p)));

  // ---- overview waveform ---------------------------------------------------------------------
  $effect(() => {
    const c = canvas;
    if (!c) return;
    const dpr = window.devicePixelRatio || 1;
    const h = 40;
    const width = Math.max(1, Math.round(skyW * dpr));
    if (c.width !== width) c.width = width;
    if (c.height !== Math.round(h * dpr)) c.height = Math.round(h * dpr);
    const g = c.getContext("2d");
    if (!g) return;
    g.setTransform(dpr, 0, 0, dpr, 0, 0);
    g.clearRect(0, 0, skyW, h);
    if (!ed.total) return;
    for (const b of blocks) {
      const x = (b.s.start / total) * skyW;
      const bw = ((b.s.end - b.s.start) / total) * skyW;
      const wave = ed.waves[waveKey(b.p.path, 0)];
      const meta = ed.metas[b.p.path];
      if (!wave || !meta || bw < 2) continue;
      const bars = Math.max(1, Math.floor(bw / 2));
      const peaks = sliceWave(wave, meta.duration, b.p.inFrame / b.p.fps, b.p.outFrame / b.p.fps, bars);
      g.fillStyle = b.color;
      g.globalAlpha = 0.85;
      const step = bw / bars;
      for (let k = 0; k < bars; k++) {
        const bh = Math.max(1, Math.sqrt(peaks[k]) * (h - 8));
        g.fillRect(x + k * step, (h - bh) / 2, Math.max(1, step - 0.6), bh);
      }
    }
    g.globalAlpha = 1;
  });

  // ---- pointer -------------------------------------------------------------------------------
  /** Right-click: the playhead goes under the pointer, so "split here" cuts where it was clicked. */
  function menuAt(e: MouseEvent, time: number) {
    ed.pause();
    ed.clearPick();
    if (ed.pieces.length) ed.seekTime(clamp(time, 0, ed.total));
    showMenu(e, timelineMenu({ onadd }));
  }
  function menuStrip(e: MouseEvent) {
    if (!stripEl) return;
    menuAt(e, secFromX(e.clientX - stripEl.getBoundingClientRect().left));
  }
  function menuSky(e: MouseEvent) {
    if (!skyEl) return;
    const r = skyEl.getBoundingClientRect();
    menuAt(e, clamp((e.clientX - r.left) / r.width, 0, 1) * ed.total);
  }

  function beginSky(e: PointerEvent) {
    if (!ed.pieces.length || e.button !== 0) return;
    drag = { kind: "sky" };
    ed.pause();
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    moveSky(e);
  }
  function moveSky(e: PointerEvent) {
    if (drag?.kind !== "sky" || !skyEl) return;
    const r = skyEl.getBoundingClientRect();
    ed.seekTime(clamp((e.clientX - r.left) / r.width, 0, 1) * ed.total);
  }

  function beginPlay(e: PointerEvent) {
    if (!ed.pieces.length || e.button !== 0) return;
    drag = { kind: "play" };
    frozen = live;
    // A press on the video strip means "whole pieces" again. Lanes stop here with their own pick.
    if (e.currentTarget === stripEl) ed.clearPick();
    ed.pause();
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    movePointer(e);
  }

  function beginEdge(id: string, edge: "in" | "out", e: PointerEvent) {
    const p = ed.pieces.find((x) => x.id === id);
    if (!p || !stripEl || e.button !== 0) return;
    ed.pause();
    ed.dragBegin();
    frozen = live;
    const x = e.clientX - stripEl.getBoundingClientRect().left;
    drag = { kind: "edge", id, edge, t0: secFromX(x), base: edge === "in" ? p.inFrame : p.outFrame, fps: p.fps };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
    e.stopPropagation();
  }

  function movePointer(e: PointerEvent) {
    if (!stripEl) return;
    const x = e.clientX - stripEl.getBoundingClientRect().left;
    hoverX = x;
    if (!drag || drag.kind === "sky") return;
    const t = secFromX(x);
    if (drag.kind === "play") ed.seekTime(clamp(t, 0, ed.total));
    else ed.trimEdgeLive(drag.id, drag.edge, drag.base + Math.round((t - drag.t0) * drag.fps));
  }

  function end() {
    if (drag?.kind === "edge") ed.dragEnd();
    drag = null;
    frozen = null;
  }

  function onWheel(e: WheelEvent) {
    if (!e.ctrlKey) return;
    e.preventDefault();
    if (e.deltaY < 0) ed.zoomIn();
    else ed.zoomOut();
  }

  function edgeKey(id: string, edge: "in" | "out", e: KeyboardEvent) {
    const dir = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
    if (!dir || e.altKey || e.ctrlKey) return;
    e.preventDefault();
    e.stopPropagation();
    ed.trimEdgeBy(id, edge, dir * (e.shiftKey ? 10 : 1));
  }

  const near = (x: number, edgeKey: string) => focusedEdge === edgeKey || (drag?.kind === "edge" && `${drag.id}:${drag.edge}` === edgeKey) || (hoverX !== null && Math.abs(hoverX - x) < NEAR_PX);
  const secs = (s: number) => (s >= 10 ? `${Math.round(s)} s` : `${s.toFixed(1)} s`);
  const zoomLabel = $derived(`${secs(ed.viewSpan)} view`);
</script>

<section class="tl" aria-label="Timeline">
  <div class="lbl">
    <span class="title">Timeline <span class="dim">· {ed.pieces.length} {ed.pieces.length === 1 ? "piece" : "pieces"} · {formatTimecode(ed.total, 1)}</span></span>
    <span class="num dim read">
      {#if ed.current}In {formatTimecode(ed.current.inFrame / ed.fps)} · Out {formatTimecode(ed.current.outFrame / ed.fps)} · <b>{pieceSeconds(ed.current).toFixed(2)} s</b>{#if ed.currentMeta} · {ed.currentMeta.video_codec} {ed.currentMeta.width}×{ed.currentMeta.height} · {+ed.currentMeta.fps.toFixed(3)} fps{/if}{/if}
    </span>
    <span class="zoombar">
      {#if ed.zoom < ed.total}<span class="num dim zoom">{zoomLabel}</span>{/if}
      <button class="z" onclick={() => ed.zoomOut()} disabled={!ed.pieces.length} aria-label="Zoom out" title="Zoom out (−)">−</button>
      <button class="z" onclick={() => ed.zoomIn()} disabled={!ed.pieces.length} aria-label="Zoom in" title="Zoom in (+, or Ctrl + wheel)">+</button>
      <button class="z fit" onclick={() => ed.zoomFit()} disabled={!ed.pieces.length} aria-label="Fit all pieces" title="Fit all (\)">Fit</button>
      {#if ed.trackList.length}
        <button class="z fit tracks" onclick={toggleLanes} aria-pressed={wantLanes} title={wantLanes ? "Hide the audio tracks" : "Show the audio tracks"}>Tracks</button>
      {/if}
    </span>
  </div>
  <!-- The overview is a slider: arrow keys are handled for the whole window by Editor.svelte. -->
  <div class="deck" class:lanes={showLanes}>
  {#if showLanes}<span class="chip overview" aria-hidden="true">Overview</span>{/if}
  <div
    bind:this={skyEl}
    bind:clientWidth={skyW}
    class="sky"
    role="slider"
    tabindex="0"
    aria-label="Playhead across the whole timeline"
    aria-valuemin={0}
    aria-valuemax={Math.round(ed.total)}
    aria-valuenow={Math.round(ed.time)}
    aria-valuetext={formatTimecode(ed.time)}
    onpointerdown={beginSky}
    oncontextmenu={menuSky}
    onpointermove={moveSky}
    onpointerup={end}
    onpointercancel={end}
  >
    {#each blocks as b (b.p.id)}
      <div
        class="blk"
        class:cur={b.i === ed.index}
        style:left={pct(b.s.start)}
        style:width={pct(b.s.end - b.s.start)}
        style:--c={b.color}
        title="{b.name} · {formatTimecode(pieceSeconds(b.p), 1)}"
      ></div>
    {/each}
    <canvas bind:this={canvas} aria-hidden="true"></canvas>
    {#if ed.pieces.length}
      <div class="zoomwin" style:left={pct(win[0])} style:width="calc({pct(win[1])} - {pct(win[0])})"></div>
      <div class="head" style:left={pct(ed.time)}></div>
    {:else}
      <p class="none">Nothing on the timeline yet</p>
    {/if}
  </div>

  </div>

  <div class="deck" class:lanes={showLanes} onwheel={onWheel}>
  {#if showLanes}<span class="chip video" aria-hidden="true">Video</span>{/if}
  <div class="graph" bind:clientWidth={w}>
  <svg
    bind:this={stripEl}
    width={w}
    height={STRIP_H}
    role="group"
    aria-label="Pieces, zoomed: drag an edge to trim"
    onpointerdown={beginPlay}
    oncontextmenu={menuStrip}
    onpointermove={movePointer}
    onpointerup={end}
    onpointercancel={end}
    onpointerleave={() => (hoverX = null)}
    style:cursor={ed.pieces.length ? "crosshair" : "default"}
  >
    {#each ticks as t (t.key)}
      <line x1={t.x} x2={t.x} y1={RULER_Y - 7} y2={RULER_Y} class="tick" />
      {#if t.x < w - 56}<text x={t.x + 4} y={RULER_Y - 10} class="tk">{t.label}</text>{/if}
    {/each}
    <rect x={PAD} y={BAND_Y} width={Math.max(0, w - 2 * PAD)} height={BAND_H} rx="6" class="band" />

    {#each shown as b (b.p.id)}
      {@const x0 = clamp(b.x0, PAD, w - PAD)}
      {@const x1 = clamp(b.x1, PAD, w - PAD)}
      {#if x1 > x0}
        <g style:--c={b.color} class:cur={b.i === ed.index}>
          <rect x={x0} y={BAND_Y} width={x1 - x0} height={BAND_H} rx="5" class="piece" />
          {#if x1 - x0 > 90}
            <text x={x0 + 10} y={BAND_Y + 17} class="name">{b.name}</text>
            <text x={x0 + 10} y={BAND_Y + 32} class="len">{formatTimecode(pieceSeconds(b.p), 1)}</text>
          {/if}
        </g>
      {/if}
    {/each}

    {#each splits as b (b.p.id)}
      {#if visible(b.x0)}
        <line x1={b.x0} x2={b.x0} y1={BAND_Y - 4} y2={BAND_Y + BAND_H + 4} class="split" />
      {/if}
    {/each}

    <!-- Ghosts: material the source still has beyond an edge. Dragging the edge outward gives it back. -->
    {#each shown as b (b.p.id)}
      {#if b.before > 0.01 && visible(b.x0)}
        {@const open = near(b.x0, `${b.p.id}:in`)}
        {@const gw = Math.min(b.before * pps, open ? GHOST_MAX_PX : 12)}
        <rect x={b.x0 - gw} y={GHOST_Y} width={gw} height="5" rx="2.5" class="ghost" class:open />
        {#if open && gw > 44}<text x={b.x0 - gw / 2} y={GHOST_Y + 12} text-anchor="middle" class="gtx">+{secs(b.before)}</text>{/if}
      {/if}
      {#if b.after > 0.01 && visible(b.x1)}
        {@const open = near(b.x1, `${b.p.id}:out`)}
        {@const gw = Math.min(b.after * pps, open ? GHOST_MAX_PX : 12)}
        <rect x={b.x1} y={GHOST_Y} width={gw} height="5" rx="2.5" class="ghost" class:open />
        {#if open && gw > 44}<text x={b.x1 + gw / 2} y={GHOST_Y + 12} text-anchor="middle" class="gtx">+{secs(b.after)}</text>{/if}
      {/if}
    {/each}

    {#each shown as b (b.p.id)}
      {#each [{ edge: "in" as const, x: b.x0, dir: 1, v: b.p.inFrame }, { edge: "out" as const, x: b.x1, dir: -1, v: b.p.outFrame }] as h (h.edge)}
        {#if visible(h.x)}
          {@const k = `${b.p.id}:${h.edge}`}
          <g
            class="handle"
            class:live={drag?.kind === "edge" && `${drag.id}:${drag.edge}` === k}
            role="slider"
            tabindex={b.i === ed.index ? 0 : -1}
            aria-label="{h.edge === 'in' ? 'Start' : 'End'} of piece {b.i + 1}, {b.name}. Arrow keys trim by a frame, Shift by ten."
            aria-valuenow={h.v}
            aria-valuemin={0}
            aria-valuemax={ed.metas[b.p.path]?.total_frames ?? b.p.outFrame}
            aria-valuetext="frame {h.v}, {formatTimecode(h.v / b.p.fps)}"
            onkeydown={(e) => edgeKey(b.p.id, h.edge, e)}
            onfocus={() => (focusedEdge = k)}
            onblur={() => (focusedEdge = null)}
            onpointerdown={(e) => beginEdge(b.p.id, h.edge, e)}
          >
            <rect x={h.dir > 0 ? h.x : h.x - 10} y={BAND_Y - 6} width="10" height={BAND_H + 12} fill="transparent" />
            <rect class="bar" x={h.x - 1.5} y={BAND_Y - 4} width="3" height={BAND_H + 8} rx="1.5" />
            <rect class="bar" x={h.dir > 0 ? h.x - 1.5 : h.x - 6.5} y={BAND_Y - 4} width="8" height="3" rx="1.5" />
            <rect class="bar" x={h.dir > 0 ? h.x - 1.5 : h.x - 6.5} y={BAND_Y + BAND_H + 1} width="8" height="3" rx="1.5" />
          </g>
        {/if}
      {/each}
    {/each}

    {#if ed.pieces.length && visible(stripX(ed.time))}
      <g transform="translate({stripX(ed.time)},{RULER_Y})" pointer-events="none">
        <line y1="-6" y2={BAND_Y + BAND_H - RULER_Y + 6} class="play" />
        <circle cy="-6" r="5" class="play-dot" />
      </g>
    {/if}
  </svg>
  </div>
  {#if showLanes}
    <AudioLanes width={w} pad={PAD} {win} onseekstart={beginPlay} onseekmove={movePointer} onseekend={end} />
  {/if}
  </div>
</section>

<style>
  .tl {
    touch-action: none;
    min-width: 0;
    /* The strip keeps PAD (10px) free at both ends, so 2px here makes 12px on the right. */
    padding: 10px 2px 10px 12px;
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .lbl {
    display: flex;
    align-items: center;
    gap: 12px;
    margin: 0 10px 8px 0;
    color: var(--text-2);
    font-size: 11.5px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .lbl > span {
    white-space: nowrap;
  }
  .title {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .dim,
  .zoom {
    color: var(--text-3);
    font-weight: 500;
  }
  .lbl b {
    color: var(--text);
    font-weight: 600;
  }
  .num {
    font-variant-numeric: tabular-nums;
    text-transform: none;
    letter-spacing: 0;
  }
  .zoombar {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .zoom {
    margin-right: 4px;
  }
  .z.tracks {
    margin-left: 8px;
  }
  .read {
    flex: 0 1 auto;
    min-width: 0;
    overflow: hidden;
    font-weight: 500;
    text-overflow: ellipsis;
  }
  .z {
    min-width: 26px;
    height: 24px;
    padding: 0 6px;
    border: 0;
    border-radius: 7px;
    background: var(--surface-2);
    color: var(--text-2);
    font-size: 13px;
    font-weight: 600;
    line-height: 1;
    cursor: pointer;
  }
  .z.fit {
    font-size: 11px;
  }
  .z[aria-pressed="true"] {
    background: var(--accent-soft);
    color: var(--accent-strong);
  }
  .z:hover:not(:disabled) {
    background: var(--surface-3);
    color: var(--text);
  }
  .z:disabled {
    opacity: 0.45;
    cursor: default;
  }
  @media (max-width: 1000px) {
    .zoom,
    .read {
      display: none;
    }
  }

  .sky {
    position: relative;
    margin: 0 10px;
    height: 44px;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    cursor: pointer;
    overflow: hidden;
  }
  .blk {
    position: absolute;
    top: 3px;
    bottom: 3px;
    border-radius: 4px;
    background: color-mix(in srgb, var(--c) 24%, transparent);
    box-shadow:
      inset 0 0 0 1px color-mix(in srgb, var(--c) 45%, transparent),
      0 0 0 0.5px var(--bg);
  }
  .blk.cur {
    background: color-mix(in srgb, var(--c) 36%, transparent);
    box-shadow: inset 0 0 0 1.5px var(--c);
  }
  canvas {
    position: absolute;
    inset: 2px 0 auto 0;
    width: 100%;
    height: 40px;
    pointer-events: none;
  }
  .none {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    margin: 0;
    color: var(--text-3);
    font-size: 12.5px;
  }
  .zoomwin {
    position: absolute;
    top: 1px;
    bottom: 1px;
    min-width: 6px;
    border: 1px dashed var(--text-2);
    border-radius: 4px;
    pointer-events: none;
  }
  .head {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    margin-left: -1px;
    background: var(--rec);
    pointer-events: none;
  }
  @media (max-height: 900px) {
    .sky {
      height: 32px;
    }
    .sky canvas {
      height: 28px;
    }
    .tl {
      padding-block: 8px;
    }
  }
  .sky:focus-visible {
    outline-offset: 2px;
  }

  .deck + .deck {
    margin-top: 6px;
  }
  /* With no gutter, the strip's own 10px padding would double up with the card's. */
  .deck:not(.lanes) {
    margin-left: -10px;
  }
  .deck.lanes {
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr);
  }
  .graph {
    min-width: 0;
  }
  /* Gutter labels, the same shape as the audio track headers. */
  .chip {
    display: flex;
    align-items: center;
    align-self: start;
    padding: 0 8px;
    border-radius: 6px;
    background: var(--surface-2);
    color: var(--text-3);
    font-size: 11.5px;
    font-weight: 600;
  }
  .chip.overview {
    height: 100%;
  }
  .chip.video {
    height: 40px;
    margin-top: 30px;
  }

  svg {
    display: block;
    overflow: visible;
  }
  .tick {
    stroke: var(--text-3);
  }
  .tk {
    font: 500 10px var(--font);
    fill: var(--text-3);
  }
  .band {
    fill: var(--surface-2);
  }
  .piece {
    fill: color-mix(in srgb, var(--c) 26%, var(--surface-solid));
    stroke: color-mix(in srgb, var(--c) 55%, transparent);
    stroke-width: 1;
  }
  .cur .piece {
    fill: color-mix(in srgb, var(--c) 40%, var(--surface-solid));
    stroke: var(--c);
    stroke-width: 1.5;
  }
  .name {
    font: 600 12.5px var(--font);
    fill: var(--text);
    pointer-events: none;
  }
  .len {
    font: 500 11px var(--font);
    fill: var(--text-2);
    pointer-events: none;
  }
  .split {
    stroke: var(--text);
    stroke-width: 1.5;
    stroke-dasharray: 3 3;
    opacity: 0.75;
    pointer-events: none;
  }
  .ghost {
    fill: var(--text-3);
    opacity: 0.35;
    pointer-events: none;
    transition:
      width var(--fast) var(--ease),
      opacity var(--fast) var(--ease);
  }
  .ghost.open {
    opacity: 0.6;
  }
  .gtx {
    font: 600 10px var(--font);
    fill: var(--text-2);
    pointer-events: none;
  }
  .handle {
    cursor: ew-resize;
  }
  .handle .bar {
    fill: var(--accent);
    opacity: 0.85;
  }
  .handle:hover .bar,
  .handle.live .bar {
    fill: var(--accent-strong);
    opacity: 1;
  }
  .handle:focus-visible {
    outline: none;
  }
  .handle:focus-visible .bar {
    fill: var(--text);
    stroke: var(--focus);
    stroke-width: 2;
    opacity: 1;
  }
  .play {
    stroke: var(--rec);
    stroke-width: 1.6;
  }
  .play-dot {
    fill: var(--bg);
    stroke: var(--rec);
    stroke-width: 1.6;
  }
</style>
