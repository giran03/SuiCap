<script lang="ts">
  // Two stacked <video> slots: the active one is on screen, the other preloads the next piece from
  // another source and takes over at the boundary. The screen has the shape of the exported video (the
  // first piece's), so a source of another shape is letterboxed here just as the export does it. A frame/time HUD and error overlays sit on
  // top. Playback is never gated on canPlayType (it answers '' for MKV files that play fine): a failed
  // load shows the overlay instead.
  import { untrack } from "svelte";
  import { ed, baseName } from "./editor-state.svelte";
  import { sourceColor } from "./palette";

  let vids = $state<(HTMLVideoElement | undefined)[]>([]);

  // Only the element itself is a dependency. attachVideo reads and writes editor state (the audio
  // mixer's status among it), which would otherwise re-run these effects in a loop.
  for (const i of [0, 1] as const) {
    $effect(() => {
      const el = vids[i];
      untrack(() => ed.attachVideo(i, el ?? null));
      return () => untrack(() => ed.attachVideo(i, null));
    });
  }

  const hud = $derived(ed.current ? `Frame ${ed.frame.toLocaleString("en-US")} / ${ed.sourceFrames.toLocaleString("en-US")}` : "");
  const rate = $derived(ed.shuttle !== 0 ? `${ed.shuttle < 0 ? "◀" : "▶"} ${Math.abs(ed.shuttle)}×` : "");
  const label = $derived(ed.current ? `${baseName(ed.current.path)} · piece ${ed.index + 1} of ${ed.pieces.length}` : "");
  const brokenHere = $derived(!!ed.current && ed.broken.includes(ed.current.path));

</script>

<div class="fit">
<div class="view" class:shaped={ed.pieces.length > 0} style:--ar={ed.outputRatio}>
  {#each [0, 1] as const as i (i)}
    <!-- svelte-ignore a11y_media_has_caption -->
    <video
      bind:this={vids[i]}
      class:on={ed.active === i && ed.pieces.length > 0}
      src={ed.slots[i].src || undefined}
      preload="auto"
      aria-label={ed.active === i ? `Video preview of ${label}` : undefined}
      aria-hidden={ed.active === i ? undefined : "true"}
      tabindex="-1"
      onloadedmetadata={() => ed.slotLoaded(i)}
      onseeked={() => ed.slotSeeked(i)}
      onplay={() => {
        if (i === ed.active) ed.playing = true;
      }}
      onpause={() => ed.slotPaused(i)}
      onended={() => ed.slotEnded(i)}
      onerror={() => ed.slotFailed(i)}
    ></video>
  {/each}

  {#if ed.pieces.length}
    <span class="hud" aria-live="off">{hud}</span>
    {#if ed.current && ed.pieces.length > 1}<span class="who" style:--c={sourceColor(ed.colorIndex(ed.current.path))}>{label}</span>{/if}
    {#if rate}<span class="hud right">{rate}</span>{/if}
  {:else}
    <div class="empty">
      {#if ed.loading}
        <p>Reading the recording…</p>
      {:else}
        <svg viewBox="0 0 48 48" aria-hidden="true"><rect x="6" y="11" width="36" height="26" rx="5" /><path d="M20 19l9 5-9 5z" /></svg>
        <p><b>Open a clip from the library, or press Add</b></p>
        <p class="sub">Pieces you keep are joined in order and saved as one file.</p>
      {/if}
    </div>
  {/if}
</div>

  <!-- Messages sit on the whole stage, so a narrow video never squeezes or clips them. -->
  {#if brokenHere && ed.current}
    <div class="missing" role="alert">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2l6.5 11.5h-13zM8 6.5v3.2M8 11.5v.1" /></svg>
      <p><b>{baseName(ed.current.path)}</b> can't be shown.</p>
      <p class="sub">The file may have been moved or deleted, or its codec can't be decoded on this PC. It can still be edited, but the export may fail.</p>
      <button class="btn" onclick={() => ed.current && ed.removeSource(ed.current.path)}>Remove its pieces</button>
    </div>
  {/if}

  {#if ed.error}
    <div class="err" role="alert">
      <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2l6.5 11.5h-13zM8 6.5v3.2M8 11.5v.1" /></svg>
      <span>{ed.error}</span>
      <button class="x" aria-label="Dismiss message" onclick={() => (ed.error = "")}>
        <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 3l6 6M9 3l-6 6" /></svg>
      </button>
    </div>
  {/if}
</div>

<style>
  /* The stage is sized to the video by Editor.svelte, so nothing shows around the screen. */
  .fit {
    position: relative;
    display: grid;
    place-items: center;
    min-width: 0;
    min-height: 0;
    /* Lets the screen measure itself against the space available. */
    container-type: size;
  }
  .view {
    position: relative;
    width: 100%;
    height: 100%;
    display: grid;
    /* Definite tracks: a video's own size must never grow the box and get cropped. */
    grid-template: minmax(0, 1fr) / minmax(0, 1fr);
    place-items: center;
    min-width: 0;
    min-height: 0;
    overflow: hidden;
    border-radius: var(--radius);
    background: #000;
  }
  /* The largest box of the output's ratio that fits the stage. */
  .view.shaped {
    width: min(100cqw, 100cqh * var(--ar));
    height: min(100cqh, 100cqw / var(--ar));
  }
  video {
    grid-area: 1 / 1;
    width: 100%;
    height: 100%;
    min-height: 0;
    object-fit: contain;
    background: #000;
    visibility: hidden;
  }
  video.on {
    visibility: visible;
  }
  .who {
    position: absolute;
    bottom: 8px;
    left: 8px;
    max-width: calc(100% - 16px);
    overflow: hidden;
    padding: 3px 8px 3px 6px;
    border-radius: var(--radius-sm);
    background: rgb(0 0 0 / 0.62);
    color: #fff;
    font: 500 11px var(--font);
    text-overflow: ellipsis;
    white-space: nowrap;
    pointer-events: none;
    border-left: 3px solid var(--c);
  }
  .hud {
    position: absolute;
    top: 8px;
    left: 8px;
    padding: 3px 8px;
    border-radius: var(--radius-sm);
    background: rgb(0 0 0 / 0.62);
    color: #fff;
    font: 500 11px var(--mono);
    font-variant-numeric: tabular-nums;
    pointer-events: none;
  }
  .hud.right {
    left: auto;
    right: 8px;
    color: var(--accent-strong);
  }
  .empty {
    grid-area: 1 / 1;
    display: grid;
    justify-items: center;
    gap: 4px;
    padding: 24px;
    color: var(--text-2);
    text-align: center;
  }
  .empty p {
    margin: 0;
  }
  .empty b {
    color: var(--text);
    font-weight: 600;
  }
  .empty svg {
    width: 52px;
    height: 52px;
    margin-bottom: 8px;
    fill: none;
    stroke: var(--text-3);
    stroke-width: 1.4;
    stroke-linejoin: round;
  }
  .sub {
    color: var(--text-3);
    font-size: 12.5px;
  }
  .missing {
    position: absolute;
    inset: 0;
    display: grid;
    align-content: center;
    justify-items: center;
    gap: 6px;
    padding: 24px;
    background: rgb(0 0 0 / 0.78);
    color: #fff;
    text-align: center;
  }
  .missing p {
    margin: 0;
    max-width: 420px;
  }
  .missing .sub {
    color: rgb(255 255 255 / 0.62);
  }
  .missing > svg {
    width: 28px;
    height: 28px;
    fill: none;
    stroke: var(--warn);
    stroke-width: 1.4;
    stroke-linejoin: round;
    stroke-linecap: round;
  }
  .btn {
    margin-top: 8px;
    height: 32px;
    padding: 0 14px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    color: inherit;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .btn:hover {
    background: var(--line-strong);
  }
  .err {
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: 12px;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border-radius: var(--radius-md);
    background: var(--surface-solid);
    color: var(--warn);
    box-shadow:
      0 0 0 1px var(--line-strong),
      var(--shadow-menu);
    font-size: 13px;
    user-select: text;
  }
  .err > span {
    flex: 1;
    color: var(--text);
  }
  .err svg {
    width: 16px;
    height: 16px;
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linejoin: round;
    stroke-linecap: round;
  }
  .x {
    display: grid;
    place-items: center;
    width: 26px;
    height: 26px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .x:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .x svg {
    width: 10px;
    height: 10px;
  }
</style>
