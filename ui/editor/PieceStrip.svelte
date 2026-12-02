<script lang="ts">
  // The pieces in output order as cards: a table of contents for the timeline. Click jumps to a
  // piece, drag reorders (pointer events: HTML5 drag and drop is off in the app window), the
  // cross removes it, and Add opens the library picker.
  import { baseName, ed } from "./editor-state.svelte";
  import { dropIndex, pieceSeconds } from "./pieces";
  import { sourceColor } from "./palette";
  import { formatTimecode } from "./time";
  import Thumb from "./Thumb.svelte";
  import { showMenu } from "../menu-state.svelte";
  import { pieceItems, stripItems } from "./menus";

  let { onadd }: { onadd: () => void } = $props();

  const DRAG_START_PX = 6;
  let listEl = $state<HTMLUListElement>();
  let cardEls = $state<(HTMLElement | undefined)[]>([]);
  let press: { from: number; x: number; id: number } | null = null;
  let drag = $state<{ from: number; dx: number; to: number } | null>(null);
  let suppressClick = false;

  const cards = $derived(
    ed.pieces.map((p, i) => ({ p, i, name: baseName(p.path), color: sourceColor(ed.colorIndex(p.path)), len: pieceSeconds(p), bad: ed.broken.includes(p.path) })),
  );

  $effect(() => {
    const el = cardEls[ed.index];
    if (el && !drag && !ed.playing) el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "auto" });
  });

  function centresWithout(skip: number) {
    return cardEls.flatMap((el, i) => {
      if (i === skip || !el) return [];
      const r = el.getBoundingClientRect();
      return [r.left + r.width / 2];
    });
  }

  function down(i: number, e: PointerEvent) {
    if (e.button !== 0) return;
    press = { from: i, x: e.clientX, id: e.pointerId };
    (e.currentTarget as Element).setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    if (!press || e.pointerId !== press.id) return;
    const dx = e.clientX - press.x;
    if (!drag && Math.abs(dx) < DRAG_START_PX) return;
    if (listEl) {
      const r = listEl.getBoundingClientRect();
      if (e.clientX < r.left + 40) listEl.scrollLeft -= 14;
      else if (e.clientX > r.right - 40) listEl.scrollLeft += 14;
    }
    drag = { from: press.from, dx, to: dropIndex(centresWithout(press.from), e.clientX) };
  }
  function up(e: PointerEvent) {
    if (!press || e.pointerId !== press.id) return;
    const d = drag;
    press = null;
    drag = null;
    if (d) {
      suppressClick = true;
      setTimeout(() => (suppressClick = false), 0);
      ed.reorder(d.from, d.to);
    }
  }
  function cancel() {
    press = null;
    drag = null;
  }

  function click(i: number) {
    if (!suppressClick) ed.jumpToPiece(i);
  }

  function key(i: number, id: string, e: KeyboardEvent) {
    if (e.altKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      e.preventDefault();
      e.stopPropagation();
      ed.reorder(i, i + (e.key === "ArrowLeft" ? -1 : 1));
      queueMicrotask(() => cardEls[clampIndex(i + (e.key === "ArrowLeft" ? -1 : 1))]?.focus());
    } else if (e.key === "Delete" || e.key === "Backspace") {
      e.preventDefault();
      e.stopPropagation();
      ed.removePiece(id);
    }
  }
  const clampIndex = (i: number) => Math.min(Math.max(i, 0), ed.pieces.length - 1);

  /** Where the drop marker sits: before the card now at slot `to` among the others. */
  const marker = $derived.by(() => {
    if (!drag) return null;
    const others = cardEls.filter((el, i) => el && i !== drag!.from) as HTMLElement[];
    if (!others.length) return null;
    return drag.to < others.length ? others[drag.to].offsetLeft - 5 : others[others.length - 1].offsetLeft + others[others.length - 1].offsetWidth + 3;
  });
</script>

<section class="strip" aria-label="Pieces">
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="row" oncontextmenu={(e) => showMenu(e, stripItems(onadd))}>
  {#if ed.pieces.length}
    <ul class="list" bind:this={listEl} aria-label="Pieces in output order">
      {#each cards as c (c.p.id)}
        <li
          class:cur={c.i === ed.index}
          class:lift={drag?.from === c.i}
          style:--c={c.color}
          style:transform={drag?.from === c.i ? `translateX(${drag.dx}px)` : undefined}
          bind:this={cardEls[c.i]}
          oncontextmenu={(e) => showMenu(e, pieceItems(c.i, { onadd }))}
        >
          <button
            class="card"
            aria-current={c.i === ed.index ? "true" : undefined}
            aria-label="Piece {c.i + 1} of {cards.length}: {c.name}, {formatTimecode(c.len, 1)}. Enter jumps here, Alt and the arrow keys move it, Delete removes it."
            onpointerdown={(e) => down(c.i, e)}
            onpointermove={move}
            onpointerup={up}
            onpointercancel={cancel}
            onclick={() => click(c.i)}
            onkeydown={(e) => key(c.i, c.p.id, e)}
          >
            <Thumb path={c.p.path} frame={c.p.inFrame} fps={c.p.fps} color={c.color} />
            <span class="meta">
              <span class="n">{c.i + 1}</span>
              <span class="nm" title={c.p.path}>{c.name}</span>
              <span class="ln">{formatTimecode(c.len, 1)}</span>
            </span>
            {#if c.bad}<span class="bad" title="This file can't be played">!</span>{/if}
          </button>
          <button class="del" aria-label="Remove piece {c.i + 1}" title="Remove piece (Del)" onclick={() => ed.removePiece(c.p.id)} onpointerdown={(e) => e.stopPropagation()}>
            <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6" /></svg>
          </button>
        </li>
      {/each}
      {#if marker !== null}<li class="marker" style:left="{marker}px" aria-hidden="true"></li>{/if}
    </ul>
  {:else}
    <p class="none">No pieces yet. Open a clip from the library, or press Add.</p>
  {/if}
    <button class="add" onclick={onadd} aria-label="Add a clip from the library" title="Add a clip from the library">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3v10M3 8h10" /></svg>
      Add
    </button>
  </div>
</section>

<style>
  .strip {
    min-width: 0;
  }
  .row {
    display: flex;
    align-items: stretch;
    gap: 8px;
  }
  .add {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-width: 72px;
    min-height: 40px;
    padding: 0 12px;
    border: 0;
    border-radius: 7px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .add:hover {
    background: var(--accent);
    color: var(--on-accent);
  }
  .add svg {
    width: 12px;
    height: 12px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.8;
    stroke-linecap: round;
  }
  .none {
    flex: 1;
    margin: 0;
    padding: 12px;
    border-radius: var(--radius-md);
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--line);
    color: var(--text-3);
    font-size: 12.5px;
  }
  .list {
    position: relative;
    display: flex;
    flex: 0 1 auto;
    gap: 8px;
    min-width: 0;
    margin: -4px;
    padding: 4px;
    overflow-x: auto;
    list-style: none;
    scroll-padding-inline: 12px;
  }
  li {
    position: relative;
    flex: none;
    width: 142px;
    touch-action: none;
  }
  li.lift {
    z-index: 2;
    opacity: 0.8;
    filter: drop-shadow(0 6px 14px rgb(0 0 0 / 0.45));
  }
  .card {
    display: block;
    width: 100%;
    padding: 0;
    border: 0;
    border-radius: 7px;
    background: var(--surface-2);
    color: var(--text);
    text-align: left;
    cursor: grab;
    box-shadow: inset 0 0 0 1px var(--line);
    border-top: 3px solid var(--c);
    transition: box-shadow var(--fast) var(--ease);
  }
  .card:hover {
    box-shadow: inset 0 0 0 1px var(--line-strong);
  }
  .cur .card {
    box-shadow:
      0 0 0 2px var(--c),
      0 0 0 4px var(--bg);
  }
  .lift .card {
    cursor: grabbing;
  }
  .meta {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 0 6px;
    padding: 5px 8px 6px;
  }
  .n {
    grid-row: span 2;
    align-self: center;
    min-width: 18px;
    padding: 1px 4px;
    border-radius: 5px;
    background: color-mix(in srgb, var(--c) 30%, transparent);
    font: 700 11px var(--font);
    text-align: center;
  }
  .nm {
    min-width: 0;
    overflow: hidden;
    font-size: 12px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ln {
    color: var(--text-3);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }
  .bad {
    position: absolute;
    top: 8px;
    left: 8px;
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--warn);
    color: #000;
    font: 700 12px var(--font);
  }
  .del {
    position: absolute;
    top: 7px;
    right: 4px;
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 6px;
    background: rgb(0 0 0 / 0.55);
    color: #fff;
    opacity: 0;
    cursor: pointer;
    transition: opacity var(--fast) var(--ease);
  }
  li:hover .del,
  .del:focus-visible {
    opacity: 1;
  }
  .del:hover {
    background: var(--rec);
  }
  .del svg {
    width: 10px;
    height: 10px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.6;
    stroke-linecap: round;
  }
  /* Short windows: the picture sits beside the text, and the height goes to the preview. */
  @media (max-height: 900px) {
    li {
      width: 232px;
    }
    .card {
      display: flex;
      align-items: center;
      overflow: hidden;
    }
    .card :global(.th) {
      flex: none;
      width: 64px;
      border-radius: 0;
    }
    .meta {
      flex: 1;
      min-width: 0;
      padding: 3px 24px 3px 6px;
    }
    .del {
      top: 50%;
      translate: 0 -50%;
    }
    .bad {
      top: 50%;
      left: 4px;
      translate: 0 -50%;
    }
  }
  .marker {
    position: absolute;
    top: 4px;
    bottom: 4px;
    width: 3px;
    margin: 0;
    border-radius: 2px;
    background: var(--accent-strong);
    pointer-events: none;
  }
</style>
