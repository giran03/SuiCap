<script lang="ts">
  // Side panel: the project's audio tracks by position (title, mute, volume 0-200, live level), one line
  // each, and the audio clip that is picked on a lane. Mute and volume are per project and are heard in
  // the preview and applied by the export.
  import Seg from "../Seg.svelte";
  import SliderField from "../SliderField.svelte";
  import { ed } from "./editor-state.svelte";
  import { formatTimecode } from "./time";
  import { showMenu } from "../menu-state.svelte";
  import { trackItems } from "./menus";

  /** Meter positions, read once per frame while something is playing. */
  let levels = $state<Map<number, number>>(new Map());

  function sameLevels(a: Map<number, number>, b: Map<number, number>) {
    if (a.size !== b.size) return false;
    for (const [k, v] of b) if (Math.abs((a.get(k) ?? -1) - v) > 0.004) return false;
    return true;
  }

  $effect(() => {
    if (!ed.playing) {
      if (levels.size) levels = new Map();
      return;
    }
    let raf = 0;
    const loop = () => {
      const next = ed.levels();
      // A meter that moved less than a pixel or so is not worth a re-render.
      if (!sameLevels(levels, next)) levels = next;
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  });

  const sel = $derived(ed.selection);
  const selTitle = $derived(sel ? (ed.trackList.find((t) => t.position === sel.position)?.title ?? "") : "");
</script>

<div class="insp" class:playing={ed.playing} role="region" aria-label="Inspector">
  {#if sel}
    <section class="card">
      <h2>Audio clip <span class="which" title={selTitle}>{selTitle}</span></h2>
      <p class="when num">
        {formatTimecode(sel.clip.start / sel.piece.fps)} – {formatTimecode(sel.clip.end / sel.piece.fps)}
        <b>{sel.clip.state === "removed" ? "Deleted" : sel.clip.state === "mute" ? "Muted" : "Playing"}</b>
      </p>
      {#if sel.clip.state === "on"}
        <div class="vol clipvol">
          <SliderField
            label="{selTitle} clip volume"
            value={sel.clip.volume}
            min={0}
            max={200}
            defaultValue={100}
            presets={[0, 50, 100, 150, 200]}
            format={(v) => `${v}%`}
            onchange={(v) => ed.setClipVolume(v)}
          />
        </div>
      {/if}
      <div class="acts">
        {#if sel.clip.state === "removed"}
          <button onclick={() => ed.restoreClip()}>Restore</button>
        {:else}
          <button onclick={() => ed.toggleMute()}>{sel.clip.state === "mute" ? "Unmute" : "Mute"}</button>
          <button class="danger" onclick={() => ed.removeCurrent()}>Delete</button>
        {/if}
        <button onclick={() => ed.clearPick()}>Done</button>
      </div>
      <p class="note">This clip only. Needs the Exact export.</p>
    </section>
  {/if}

  <section class="card">
    <h2>Audio tracks</h2>
    {#if !ed.pieces.length}
      <p class="dim">Tracks appear when a clip is open.</p>
    {:else if !ed.trackList.length}
      <p class="dim">These clips have no audio.</p>
    {:else}
      <ul class="tracks">
        {#each ed.trackList as t (t.position)}
          <li class:muted={t.mute} oncontextmenu={(e) => showMenu(e, trackItems(t.position))}>
            <span class="ttl" title={t.inAll ? t.title : `${t.title}: some clips have no such track, so it is silent there`}>{t.title}{#if !t.inAll}<i class="part" aria-hidden="true">*</i>{/if}</span>
            <div class="vol">
              <SliderField
                label="{t.title} volume"
                value={t.volume}
                min={0}
                max={200}
                defaultValue={100}
                presets={[0, 50, 100, 150, 200]}
                format={(v) => `${v}%`}
                onchange={(v) => ed.setVolume(t.position, v)}
              />
            </div>
            <button
              class="mute"
              class:on={t.mute}
              aria-pressed={t.mute}
              aria-label="Mute {t.title}"
              title={t.mute ? "Unmute" : "Mute"}
              onclick={() => ed.setMute(t.position, !t.mute)}
            >
              <svg viewBox="0 0 16 16" aria-hidden="true">
                <path d="M3 6.5h2.5L9 3.5v9L5.5 9.5H3z" />
                {#if t.mute}<path d="M11.5 6l3 4M14.5 6l-3 4" />{:else}<path d="M11.5 6a3 3 0 010 4M13 4.5a5.5 5.5 0 010 7" />{/if}
              </svg>
            </button>
            <div class="meter" role="meter" aria-label="{t.title} level" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round((levels.get(t.position) ?? 0) * 100)}>
              <i style:transform="scaleX({t.mute ? 0 : (levels.get(t.position) ?? 0)})"></i>
            </div>
          </li>
        {/each}
      </ul>
      <div class="out">
        <span class="lbl">In the export</span>
        <Seg
          label="Audio tracks in the export"
          value={ed.audioMode}
          onselect={(v) => (ed.audioMode = v)}
          options={[
            { value: "separate", label: "Separate", hint: "One track per source track, as recorded" },
            { value: "mixdown", label: "Mix to one", hint: "Everything on one track: Discord plays only the first track. Needs the Exact export." },
          ]}
        />
      </div>
      {#if ed.activeAudioStatus === "preparing"}
        <p class="note" role="status">Preparing the track audio. The preview is silent for a moment.</p>
      {:else if ed.activeAudioStatus === "unavailable"}
        <p class="note warn" role="status">Track audio could not be prepared, so the preview plays the file's own sound. Mute and volume still apply to the export.</p>
      {/if}
    {/if}
  </section>

</div>

<style>
  .insp {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  /* The track list is the panel: its card runs the full height, with the export choice resting at the foot. */
  .insp > .card:last-child {
    display: flex;
    flex: 1;
    flex-direction: column;
  }
  .card {
    padding: 10px 12px;
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  h2 {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    margin: 0 0 3px;
    color: var(--text-2);
    font: 600 11.5px var(--font);
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .which {
    min-width: 0;
    overflow: hidden;
    color: var(--text-3);
    letter-spacing: 0;
    text-overflow: ellipsis;
    text-transform: none;
    white-space: nowrap;
  }
  .dim,
  .note {
    margin: 0;
    color: var(--text-3);
    font-size: 12px;
    line-height: 1.4;
  }
  .note {
    margin-top: 8px;
  }
  .note.warn {
    color: var(--warn);
  }
  .clipvol {
    margin-top: 10px;
  }
  .clipvol :global(.range) {
    gap: 8px;
  }
  .clipvol :global(output) {
    width: 52px;
  }
  .acts {
    display: flex;
    gap: 6px;
    margin-top: 10px;
  }
  .acts button {
    flex: 1;
    height: 28px;
    border: 0;
    border-radius: 7px;
    background: var(--surface-3);
    color: var(--text);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }
  .acts button:hover {
    background: var(--line-strong);
  }
  .acts .danger:hover {
    background: var(--rec-soft);
    color: var(--rec);
  }
  .tracks {
    display: grid;
    gap: 0;
    margin-bottom: 6px !important;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  /* One line per track: name, volume slider with its value, mute. The level meter is a thin line along the bottom. */
  .tracks li {
    position: relative;
    display: grid;
    grid-template-columns: minmax(0, 1fr) 26px;
    grid-template-areas:
      "ttl mute"
      "vol vol";
    align-items: center;
    gap: 0 8px;
    padding: 2px 0;
  }
  .tracks li + li {
    border-top: 1px solid var(--line);
  }
  .ttl {
    grid-area: ttl;
  }
  .mute {
    grid-area: mute;
  }
  .tracks .vol {
    grid-area: vol;
  }
  .out {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-top: auto;
    padding-top: 7px;
    border-top: 1px solid var(--line);
  }
  .out :global(.seg button) {
    min-width: 0;
    padding: 0 9px;
  }
  .out {
    flex: none;
  }
  .lbl {
    color: var(--text-3);
    font-size: 11.5px;
    font-weight: 600;
    white-space: nowrap;
  }
  .ttl {
    overflow: hidden;
    line-height: 1.3;
    font-size: 12.5px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .muted .ttl {
    color: var(--text-3);
    text-decoration: line-through;
  }
  .part {
    margin-left: 2px;
    color: var(--text-3);
    font-style: normal;
  }
  .mute {
    display: grid;
    place-items: center;
    width: 26px;
    height: 18px;
    padding: 0;
    border: 0;
    border-radius: 7px;
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
  }
  .mute:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .mute.on {
    background: var(--rec-soft);
    color: var(--rec);
  }
  .mute svg {
    width: 15px;
    height: 15px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .meter {
    position: absolute;
    right: 0;
    bottom: 0;
    left: 0;
    height: 2px;
    overflow: hidden;
    border-radius: 1px;
    background: var(--surface-3);
    /* At rest an empty meter reads as a second slider, so it only shows during playback. */
    opacity: 0;
    transition: opacity var(--fast) var(--ease);
  }
  .playing .meter {
    opacity: 1;
  }
  .meter i {
    display: block;
    height: 100%;
    background: linear-gradient(to right, var(--ok) 0 70%, var(--warn) 70% 90%, var(--rec) 90%);
    transform-origin: left;
    will-change: transform;
  }
  .vol :global(.range) {
    gap: 4px;
  }
  .vol :global(input[type="range"]) {
    flex: 1;
    width: 100%;
    min-width: 0;
  }
  .vol :global(output),
  .vol :global(.exact) {
    width: 40px;
    height: 20px;
    padding: 0 4px;
  }
  .when {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    margin: 0;
    font-size: 12.5px;
  }
  .when b {
    font-weight: 600;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
</style>
