<script lang="ts">
  // Export: Fast (lossless, stream copy) or Exact (re-encode). Fast is offered only when the sources
  // match and no volume was changed; otherwise the panel says why. Estimate, progress, cancel and the
  // saved file come from the backend (edit_estimate, edit_export, edit_cancel, edit_finished).
  import { onMount, untrack } from "svelte";
  import Icon from "../Icon.svelte";
  import { api, errorText, type CompatResult, type EncoderInfo, type ExportQuality } from "../api";
  import Select from "../Select.svelte";
  import Seg from "../Seg.svelte";
  import {
    buildRequest, CODEC_NAMES, codecChoices, CUSTOM_PRESET, EXPORT_PRESETS, fastBlockReason, largestLeadIn, toSpecs,
    type SizeChoice,
  } from "./exportOptions";
  import { ed, leadKey } from "./editor-state.svelte";
  import { formatBytes, formatTimecode } from "./time";
  import type { Codec } from "../api";

  let mode = $state<"lossless" | "exact">("lossless");
  let codec = $state<Codec>("h264");
  let size = $state<SizeChoice>("original");
  let quality = $state<ExportQuality>("standard");
  let container = $state<"mp4" | "mkv">("mp4");

  let encoders = $state<EncoderInfo[] | null>(null);
  let compat = $state<CompatResult | null>(null);
  let estimate = $state<number | null>(null);
  let estimateFailed = $state(false);
  /** Folder chosen with Browse; null means beside the first clip, where the clips are kept. */
  let outDir = $state<string | null>(null);
  let pickError = $state("");

  const choices = $derived(codecChoices(encoders ?? []));
  const fastReason = $derived(fastBlockReason({ compat, tracks: ed.tracks, audio: ed.audioMode, pieces: ed.pieces }));
  const fastOk = $derived(fastReason === null);
  const effective = $derived<"lossless" | "exact">(mode === "lossless" && fastOk ? "lossless" : "exact");
  const noEncoder = $derived(effective === "exact" && encoders !== null && choices.length === 0);
  const lead = $derived(largestLeadIn(ed.pieces, ed.leads, leadKey));
  const canGo = $derived(ed.pieces.length > 0 && !ed.exporting && !noEncoder && !(effective === "exact" && ed.ffmpeg === false));

  let preset = $state(CUSTOM_PRESET);
  const targetMb = $derived(EXPORT_PRESETS.find((p) => p.id === preset)?.targetMb ?? null);
  const req = $derived(buildRequest(ed.pieces, ed.tracks, { mode: effective, codec, size, quality, audio: ed.audioMode, container, targetMb }));
  // Only a size limit can fail to be met: a clip too long for it hits the lowest bitrate the export allows.
  const overLimit = $derived(targetMb !== null && estimate !== null && estimate > targetMb * 1024 * 1024);

  /** A preset sets the options in one go; touching any option afterwards makes it Custom again. */
  function applyPreset(id: string) {
    preset = id;
    const p = EXPORT_PRESETS.find((x) => x.id === id);
    if (!p || id === CUSTOM_PRESET) return;
    mode = "exact";
    container = "mp4";
    ed.audioMode = "mixdown";
    if (choices.some((c) => c.codec === "h264")) codec = "h264";
    size = p.size ?? "original";
    quality = p.quality ?? "standard";
  }
  const custom = () => (preset = CUSTOM_PRESET);

  onMount(() => {
    api.editEncoders().then((e) => {
      encoders = e;
      const list = codecChoices(e);
      if (list.length && !list.some((c) => c.codec === codec)) codec = (list.find((c) => c.codec === "h264") ?? list[0]).codec;
    }).catch(() => (encoders = []));
  });

  // Compatibility of the pieces for a lossless join (debounced: dragging an edge changes the pieces often).
  // Only the set of source files matters, so trimming or splitting does not re-check anything.
  const sourcesKey = $derived([...new Set(ed.pieces.map((p) => p.path))].join("\n"));
  $effect(() => {
    if (!sourcesKey) {
      compat = null;
      return;
    }
    const specs = untrack(() => toSpecs(ed.pieces));
    let live = true;
    const t = setTimeout(() => {
      api.editCompat(specs).then((c) => live && (compat = c)).catch(() => live && (compat = null));
    }, 300);
    return () => {
      live = false;
      clearTimeout(t);
    };
  });

  // Estimated size, debounced the same way.
  $effect(() => {
    const r = req;
    if (!r.pieces.length) {
      estimate = null;
      return;
    }
    let live = true;
    const t = setTimeout(() => {
      api.editEstimate(r).then((n) => {
        if (!live) return;
        estimate = n;
        estimateFailed = false;
      }).catch(() => {
        if (!live) return;
        estimate = null;
        estimateFailed = true;
      });
    }, 350);
    return () => {
      live = false;
      clearTimeout(t);
    };
  });

  function pickContainer(v: "mp4" | "mkv") {
    container = v;
    custom();
  }
  const presetOptions = EXPORT_PRESETS.map((p) => ({ value: p.id, label: p.label, sub: p.hint }));

  async function browse() {
    pickError = "";
    try {
      const dir = await api.editPickExportDir();
      if (dir) outDir = dir;
    } catch (e) {
      pickError = errorText(e);
    }
  }

  const folderName = (p: string) => p.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || p;

  const sizeOptions: { value: SizeChoice; label: string }[] = [
    { value: "original", label: "Original" },
    { value: "p1080", label: "1080p" },
    { value: "p720", label: "720p" },
    { value: "p480", label: "480p" },
  ];
  const qualityOptions: { value: ExportQuality; label: string }[] = [
    { value: "high", label: "High" },
    { value: "standard", label: "Standard" },
    { value: "small", label: "Small" },
  ];
  const codecOptions = $derived(choices.map((c) => ({ value: c.codec, label: CODEC_NAMES[c.codec], tag: c.hardware ? "GPU" : undefined, sub: c.hardware ? undefined : "Software: slower" })));
  const pct = $derived(Math.round(ed.exportPercent));
</script>

<div class="col">
<section class="card" aria-label="Export options">
  <h2>Export</h2>

  <div class="field">
    <span class="lbl">Preset</span>
    <Select label="Export preset" options={presetOptions} value={preset} onselect={applyPreset} minWidth={0} fill />
  </div>
  <div class="field">
    <span class="lbl" id="exp-mode">Mode</span>
    <div class="pair">
    <Seg
      label="Export mode"
      value={effective}
      onselect={(v) => {
        mode = v;
        custom();
      }}
      options={[
        { value: "lossless", label: "Fast", disabled: !fastOk, hint: fastReason ?? "Copies the video without re-encoding" },
        { value: "exact", label: "Exact", hint: "Re-encodes: every cut is frame-exact" },
      ]}
    />
    <Seg
      label="File format"
      value={container}
      onselect={pickContainer}
      options={[
        { value: "mp4", label: "MP4" },
        { value: "mkv", label: "MKV" },
      ]}
    />
  </div>
  </div>
  {#if fastReason}
    <p class="why" role="status"><Icon name="info" size={16} /><span>{fastReason}</span></p>
  {:else if effective === "lossless"}
    <p class="note">
      Fast copies the video as it is, with no quality loss.
      {#if lead > 0.01}Each piece starts at the keyframe before its In, up to <b>{lead.toFixed(2)} s</b> early. Use Exact for frame-accurate cuts.{:else}Every piece starts on a keyframe here, so the cuts are exact.{/if}
    </p>
  {/if}

  {#if effective === "exact"}
    <div class="field">
      <span class="lbl">Codec</span>
      {#if encoders === null}
        <p class="note">Checking the encoders…</p>
      {:else if choices.length === 0}
        <p class="why" role="alert">No video encoder is available{ed.ffmpeg === false ? ": ffmpeg.exe is missing from this install" : ""}.</p>
      {:else}
        <Select label="Video codec" options={codecOptions} value={codec} onselect={(v) => { codec = v; custom(); }} minWidth={0} fill />
      {/if}
    </div>
    {#if targetMb !== null}
      <p class="note">
        Size and quality are chosen to fit <b>{targetMb} MB</b>: a longer clip gets a lower bitrate, and the picture shrinks when there are too few bits for it.
      </p>
      {#if overLimit}
        <p class="why" role="status"><Icon name="info" size={16} /><span>This clip is too long to fit {targetMb} MB at a watchable quality. Trim it or pick a larger limit.</span></p>
      {/if}
    {:else}
      <div class="field">
        <span class="lbl">Size</span>
        <Seg label="Output size" options={sizeOptions} value={size} onselect={(v) => { size = v; custom(); }} />
      </div>
      <div class="field">
        <span class="lbl">Quality</span>
        <Seg label="Quality" options={qualityOptions} value={quality} onselect={(v) => { quality = v; custom(); }} />
      </div>
    {/if}
  {/if}

  <div class="dock" role="group" aria-label="Export">
    {#if ed.exportPhase === "running"}
      <div class="bar" role="progressbar" aria-label="Export progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct}>
        <i style:width="{ed.exportPercent}%"></i>
      </div>
      <div class="row">
        <span class="num">{pct}%{ed.exportSpeed ? ` · ${ed.exportSpeed}` : ""}</span>
        <button class="btn" onclick={() => ed.cancelExport()}>Cancel</button>
      </div>
    {:else}
      {#if ed.exportPhase === "failed"}
        <p class="fail" role="alert">{ed.exportMessage}</p>
      {:else if ed.exportPhase === "cancelled"}
        <p class="note" role="status">Export cancelled. Nothing was saved.</p>
      {/if}
      <div class="dest">
        <button class="where" onclick={browse} disabled={ed.exporting} title={outDir ?? "Saved next to the first clip, in its own folder. Click to choose another folder."} aria-label="Export folder: {outDir ?? 'next to the first clip'}. Click to browse.">
          <Icon name="folder_open" size={18} />
          <span class="path">{outDir ? folderName(outDir) : "Next to the clip"}</span>
          <span class="act">Browse…</span>
        </button>
        {#if outDir}
          <button class="reset" onclick={() => (outDir = null)} aria-label="Use the default folder" title="Back to the default folder"><Icon name="restart_alt" size={18} /></button>
        {/if}
      </div>
      {#if pickError}<p class="fail" role="alert">{pickError}</p>{/if}
      <div class="row">
        <span class="est">
          {#if estimate !== null}About <b>{formatBytes(estimate)}</b> · {formatTimecode(ed.total, 0)}{:else if estimateFailed}Size unknown{:else if ed.pieces.length}Estimating…{:else}&nbsp;{/if}
        </span>
        <button class="btn primary" disabled={!canGo} onclick={() => ed.startExport({ ...req, out_dir: outDir })}>
          {effective === "lossless" ? "Export fast" : "Export exact"}
        </button>
      </div>
    {/if}
  </div>
</section>
</div>

<style>
  .card {
    display: flex;
    flex-direction: column;
    padding: 8px 12px 0;
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  h2 {
    margin: 0 0 4px;
    color: var(--text-2);
    font: 600 11.5px var(--font);
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .field {
    display: grid;
    grid-template-columns: 52px minmax(0, 1fr);
    align-items: center;
    gap: 4px 8px;
    justify-items: start;
    margin-bottom: 4px;
  }
  .field > :global(.note),
  .field > :global(.why) {
    grid-column: 1 / -1;
    margin-bottom: 0;
  }
  .field :global(.seg),
  .field :global(.sel) {
    max-width: 100%;
  }
  /* Half-width columns: the option buttons give up some padding so a row of three still fits. */
  .card :global(.seg button) {
    min-width: 0;
    height: 26px;
    padding: 0 8px;
  }
  /* The card has to fit beside the preview at the smallest window: rows are a little tighter than elsewhere. */
  .card :global(.sel) {
    height: 30px;
  }
  /* Mode and format share a row: at the smallest window the card has no height for a row each. */
  .pair {
    display: flex;
    gap: 6px;
    min-width: 0;
  }
  .lbl {
    color: var(--text-3);
    font-size: 11.5px;
    font-weight: 600;
  }
  .note,
  .why {
    margin: 0 0 5px;
    color: var(--text-3);
    font-size: 12px;
    line-height: 1.4;
  }
  .note b {
    color: var(--text-2);
    font-weight: 600;
  }
  /* Why Fast is unavailable: a quiet inline notice, not a block of warning-coloured prose. */
  .why {
    display: flex;
    gap: 6px;
    align-items: flex-start;
    padding: 5px 8px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--text-2);
    font-size: 11.5px;
  }
  .why :global(.ms) {
    margin-top: 1px;
    color: var(--warn);
  }
  /* The action bar is the foot of the card: folder, size estimate and the button, under a hairline. */
  .dock {
    display: grid;
    gap: 5px;
    margin-top: auto;
    padding: 7px 0 8px;
    border-top: 1px solid var(--line);
  }
  .dest {
    display: flex;
    gap: 4px;
  }
  .where {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 8px;
    min-width: 0;
    height: 30px;
    padding: 0 6px 0 10px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text-2);
    font-size: 12.5px;
    text-align: left;
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  .where:hover:not(:disabled) {
    background: var(--surface-3);
  }
  .where:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    color: var(--text);
    font-weight: 550;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .act {
    flex: none;
    padding: 3px 8px;
    border-radius: 6px;
    background: var(--surface-3);
    color: var(--text-2);
    font-size: 12px;
    font-weight: 600;
  }
  .where:hover:not(:disabled) .act {
    color: var(--text);
  }
  .reset {
    display: grid;
    flex: none;
    place-items: center;
    width: 30px;
    height: 30px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    color: var(--text-2);
    cursor: pointer;
  }
  .reset:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .est,
  .num {
    min-width: 0;
    color: var(--text-2);
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
  }
  .est b {
    color: var(--text);
  }
  .btn {
    height: 32px;
    padding: 0 16px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    color: var(--text);
    font-size: 12.5px;
    font-weight: 600;
    white-space: nowrap;
    cursor: pointer;
    transition: background var(--fast) var(--ease);
  }
  .btn:hover:not(:disabled) {
    background: var(--line-strong);
  }
  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.primary:hover:not(:disabled) {
    background: var(--accent-strong);
  }
  .bar {
    height: 8px;
    overflow: hidden;
    border-radius: 4px;
    background: var(--surface-3);
  }
  .bar i {
    display: block;
    height: 100%;
    border-radius: 4px;
    background: var(--accent);
    transition: width var(--med) var(--ease);
  }
  .fail {
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius-md);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: 12.5px;
    user-select: text;
  }
</style>
