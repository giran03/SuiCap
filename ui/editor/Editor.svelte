<script lang="ts">
  // The editor tab of the main window: Cut & Join. Viewer and side panel (audio tracks and piece info,
  // export) on top, the transport and edit buttons, the piece strip and the timeline below. Keyboard
  // first: press ? for every shortcut. The tab stays mounted while another one is shown, so `active`
  // says whether it may react to keys and play.
  import AddPicker from "./AddPicker.svelte";
  import { ed, STORAGE_KEY } from "./editor-state.svelte";
  import ExportPanel from "./ExportPanel.svelte";
  import { historyKey } from "./history";
  import { menu, showMenu } from "../menu-state.svelte";
  import { timelineMenu } from "./menus";
  import Icon from "../Icon.svelte";
  import Inspector from "./Inspector.svelte";
  import PieceStrip from "./PieceStrip.svelte";
  import Timeline from "./Timeline.svelte";
  import Viewer from "./Viewer.svelte";
  import { formatTimecode } from "./time";

  let { active = true }: { active?: boolean } = $props();

  let adding = $state(false);
  let help = $state(false);

  // The preview column is as wide as the video is tall (so the picture meets its edges, with no panel
  // around it). The audio tracks sit left of it and the export panel right; both share what is left,
  // never less than SIDES_MIN together, and always equal, so the preview sits in the middle.
  const SIDES_MIN = 560;
  const PAD = 28;
  const GAP = 12;
  let stageH = $state(0);
  let mainW = $state(0);
  const stageW = $derived(
    stageH > 0 && mainW > 0 ? Math.round(Math.max(320, Math.min(stageH * ed.outputRatio, mainW - 2 * PAD - 2 * GAP - SIDES_MIN))) : 0,
  );

  // Leaving the tab stops playback; the picture and the project stay as they are.
  $effect(() => {
    if (!active) {
      ed.pause();
      help = false;
    }
  });

  $effect(() => {
    ed.overlay = adding;
  });

  // Autosave: the pieces and track settings, restored when the editor opens with no files pending.
  // Debounced: dragging a trim edge changes the project many times a second.
  $effect(() => {
    const json = ed.projectJson;
    if (!ed.restored) return;
    const timer = setTimeout(() => save(json), 300);
    return () => clearTimeout(timer);
  });
  function save(json: string) {
    try {
      localStorage.setItem(STORAGE_KEY, json);
    } catch {
      /* storage unavailable: the project just isn't remembered */
    }
  }
  const flush = () => ed.restored && save(ed.projectJson);

  const off = $derived(!ed.pieces.length);
  const sel = $derived(ed.selection);
  const lane = $derived(sel ? (ed.trackList.find((t) => t.position === sel.position)?.title ?? "") : "");

  function onKey(e: KeyboardEvent) {
    if (!active || menu.open) return;
    const el = e.target instanceof Element ? e.target : null;
    if (el?.closest("input, select, textarea, [contenteditable]")) return;
    if (e.key === "Escape" && help) {
      help = false;
      return;
    }
    if (e.key === "Escape" && ed.picked && !ed.overlay) {
      ed.clearPick();
      return;
    }
    if (e.key === "?" && !adding) {
      e.preventDefault();
      help = !help;
      return;
    }
    if (ed.overlay) return;
    const h = historyKey(e);
    if (h) {
      e.preventDefault();
      if (h === "undo") ed.undo();
      else ed.redo();
      return;
    }
    if (e.metaKey || !ed.pieces.length) return;
    if (e.altKey) {
      if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
        e.preventDefault();
        ed.moveCurrent(e.key === "ArrowLeft" ? -1 : 1);
      }
      return;
    }
    const seconds = e.ctrlKey ? 5 : e.shiftKey ? 1 : 0;
    switch (e.key) {
      case " ":
        if (el?.closest("button")) return; // Space on a focused button presses it
        e.preventDefault();
        ed.toggle();
        break;
      case "ArrowLeft":
      case "ArrowRight": {
        e.preventDefault();
        const dir = e.key === "ArrowLeft" ? -1 : 1;
        if (seconds) ed.nudgeSeconds(dir * seconds);
        else ed.step(dir);
        break;
      }
      case "ArrowUp":
        e.preventDefault();
        ed.prevBoundary();
        break;
      case "ArrowDown":
        e.preventDefault();
        ed.nextBoundary();
        break;
      case "Home":
        e.preventDefault();
        ed.seekStart();
        break;
      case "End":
        e.preventDefault();
        ed.seekEnd();
        break;
      case "Delete":
      case "Backspace":
        e.preventDefault();
        if (e.shiftKey && !ed.picked) ed.keepOnlyCurrent();
        else ed.removeCurrent();
        break;
      default: {
        if (e.ctrlKey) return;
        const k = e.key.toLowerCase();
        if (k === "s") ed.splitAtPlayhead();
        else if (k === "m") ed.toggleMute();
        else if (k === "0") ed.clearPick();
        else if (/^[1-9]$/.test(k)) ed.pickLane(Number(k) - 1);
        else if (k === "i") ed.trimInToPlayhead();
        else if (k === "o") ed.trimOutToPlayhead();
        else if (k === "j") ed.shuttleBackward();
        else if (k === "k") ed.pause();
        else if (k === "l") ed.shuttleForward();
        else if (e.key === "[") ed.prevBoundary();
        else if (e.key === "]") ed.nextBoundary();
        else if (e.key === "+" || e.key === "=") ed.zoomIn();
        else if (e.key === "-" || e.key === "_") ed.zoomOut();
        else if (e.key === "\\") ed.zoomFit();
        else return;
        e.preventDefault();
      }
    }
  }

  const keyGroups: { title: string; rows: [string[], string][] }[] = [
    {
      title: "Playback",
      rows: [
        [["Space"], "Play or pause"],
        [["←", "→"], "One frame (Shift 1 s, Ctrl 5 s)"],
        [["J", "K", "L"], "Shuttle back, pause, forward (press again for 2×, 4×)"],
        [["↑", "↓"], "Previous or next piece boundary"],
        [["[", "]"], "Previous or next piece boundary"],
        [["Home", "End"], "Start or end of the timeline"],
      ],
    },
    {
      title: "Editing",
      rows: [
        [["S"], "Split the piece, or the picked audio track, at the playhead"],
        [["Del"], "Delete the picked audio clip, or remove the piece"],
        [["M"], "Mute or unmute the picked clip, or the piece's audio"],
        [["1", "…", "9"], "Pick that audio track under the playhead"],
        [["0", "Esc"], "Back to whole pieces (all tracks)"],
        [["Shift", "Del"], "Keep only this piece"],
        [["I", "O"], "Trim the piece's start or end to the playhead"],
        [["Alt", "←", "→"], "Move the piece earlier or later"],
        [["Ctrl", "Z"], "Undo"],
        [["Ctrl", "Y"], "Redo (also Ctrl+Shift+Z)"],
      ],
    },
    {
      title: "Timeline",
      rows: [
        [["+", "−"], "Zoom in or out (also Ctrl + wheel)"],
        [["\\"], "Fit all pieces"],
        [["Tab"], "Reach the piece edges; ← → trim them by a frame (Shift 10)"],
        [["?"], "This list"],
      ],
    },
  ];
</script>

<svelte:window onkeydown={onKey} onpagehide={flush} onbeforeunload={flush} />

<div class="app">
  <main bind:clientWidth={mainW} style:grid-template-columns={`minmax(280px, 1fr) ${stageW || 560}px minmax(280px, 1fr)`}>
    <aside class="side" aria-label="Audio tracks">
      <div class="col"><Inspector /></div>
    </aside>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="stage" bind:clientHeight={stageH} oncontextmenu={(e) => showMenu(e, timelineMenu({ onadd: () => (adding = true) }))}><Viewer /></div>
    <aside class="side" aria-label="Export">
      <ExportPanel />
    </aside>
  </main>

  <div class="transport" role="toolbar" aria-label="Playback and editing">
    <div class="grp" role="group" aria-label="Playback">
      <button class="btn ic" disabled={off} onclick={() => ed.seekStart()} aria-label="Go to start" title="Go to start (Home)"><Icon name="first_page" /></button>
      <button class="btn ic" disabled={off} onclick={() => ed.prevBoundary()} aria-label="Previous cut" title="Previous cut (↑ or [)"><Icon name="skip_previous" /></button>
      <button class="btn ic" disabled={off} onclick={() => ed.step(-1)} aria-label="Previous frame" title="Previous frame (←)"><Icon name="chevron_left" /></button>
      <button class="btn ic play" disabled={off} onclick={() => ed.toggle()} aria-label={ed.playing ? "Pause" : "Play"} title="Play or pause (Space)"><Icon name={ed.playing ? "pause" : "play_arrow"} size={24} fill /></button>
      <button class="btn ic" disabled={off} onclick={() => ed.step(1)} aria-label="Next frame" title="Next frame (→)"><Icon name="chevron_right" /></button>
      <button class="btn ic" disabled={off} onclick={() => ed.nextBoundary()} aria-label="Next cut" title="Next cut (↓ or ])"><Icon name="skip_next" /></button>
      <button class="btn ic" disabled={off} onclick={() => ed.seekEnd()} aria-label="Go to end" title="Go to end (End)"><Icon name="last_page" /></button>
    </div>
    <span class="gap"></span>
    <div class="grp" role="group" aria-label="Edit">
      <button class="btn txt" disabled={off} onclick={() => ed.splitAtPlayhead()} title="{sel ? `Cut ${lane}` : 'Split all tracks'} at the playhead (S)"><Icon name="content_cut" /><span class="l">Split</span></button>
      <button class="btn txt" disabled={off} onclick={() => ed.trimInToPlayhead()} title="Start this piece here (I)"><Icon name="align_horizontal_left" /><span class="l">Set In</span></button>
      <button class="btn txt" disabled={off} onclick={() => ed.trimOutToPlayhead()} title="End this piece here (O)"><Icon name="align_horizontal_right" /><span class="l">Set Out</span></button>
      <button class="btn txt" disabled={off} onclick={() => ed.toggleMute()} title={sel ? "Mute or unmute the picked clip (M)" : "Mute or unmute this piece's audio (M)"}><Icon name={sel?.clip.state === "mute" ? "volume_up" : "volume_off"} /><span class="l">{sel?.clip.state === "mute" ? "Unmute" : "Mute"}</span></button>
      <button class="btn txt danger" disabled={off} onclick={() => ed.removeCurrent()} title={sel ? "Delete the picked audio clip (Del)" : "Remove this piece (Del)"}><Icon name="delete" /><span class="l">{sel ? "Delete clip" : "Remove"}</span></button>
      <button class="btn txt" disabled={off || ed.pieces.length < 2} onclick={() => ed.keepOnlyCurrent()} title="Keep only this piece (Shift+Del)"><Icon name="crop" /><span class="l">Keep only</span></button>
    </div>
    {#if sel}
      <button class="scope" onclick={() => ed.clearPick()} title="Back to all tracks (Esc)">{lane} only <Icon name="close" size={14} /></button>
    {/if}
    <span class="gap"></span>
    <div class="grp" role="group" aria-label="History">
      <button class="btn ic" disabled={!ed.canUndo} onclick={() => ed.undo()} aria-label="Undo" title="Undo (Ctrl+Z)"><Icon name="undo" /></button>
      <button class="btn ic" disabled={!ed.canRedo} onclick={() => ed.redo()} aria-label="Redo" title="Redo (Ctrl+Y)"><Icon name="redo" /></button>
    </div>
    <span class="sp"></span>
    <span class="tc num" aria-live="off">{formatTimecode(ed.time)}<small> / {formatTimecode(ed.total)}</small></span>
    <div class="helpwrap">
      <button class="btn ic help" onclick={() => (help = !help)} aria-label="Keyboard shortcuts" aria-expanded={help} aria-controls="keys-help" title="Keyboard shortcuts (?)"><Icon name="keyboard" /></button>
      {#if help}
        <div class="pop" id="keys-help" role="dialog" aria-label="Keyboard shortcuts">
          {#each keyGroups as g (g.title)}
            <h3>{g.title}</h3>
            <dl>
              {#each g.rows as [keys, what] (keys.join("+"))}
                <dt>{#each keys as k}<kbd>{k}</kbd>{/each}</dt>
                <dd>{what}</dd>
              {/each}
            </dl>
          {/each}
        </div>
      {/if}
    </div>
  </div>

  <div class="strip"><PieceStrip onadd={() => (adding = true)} /></div>
  <div class="tlwrap"><Timeline onadd={() => (adding = true)} /></div>

  {#if ed.notice}
    <div class="toast" role="status">
      <span class="msg">{ed.notice}</span>
      {#if ed.noticeAction}<button class="act" onclick={() => ed.noticeAction?.run()}>{ed.noticeAction.label}</button>{/if}
    </div>
  {/if}
  {#if adding}<AddPicker onclose={() => (adding = false)} />{/if}
</div>

<style>
  /* Everything lines up to --pad, the dashboard's own side margin, so the tab reads as part of it. */
  .app {
    --pad: 28px;
    position: relative;
    display: grid;
    /* Without this the single column is as wide as its content, and a wide preview pushes the export panel out of the window. */
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto auto auto;
    height: 100%;
    overflow: hidden;
  }
  main {
    display: grid;
    gap: 12px;
    min-height: 0;
    padding: 0 var(--pad);
  }
  .stage {
    display: grid;
    min-width: 0;
    min-height: 0;
  }
  /* Audio tracks left of the preview, export right of it. Each is one column of cards. */
  aside {
    display: flex;
    min-width: 0;
    min-height: 0;
  }
  /* The scrollbar sits in the gap beside the column, so card edges stay level with everything else. */
  aside > :global(.col) {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 12px;
    min-width: 0;
    min-height: 0;
    overflow-y: auto;
    scrollbar-gutter: stable;
  }
  aside > :global(.col) {
    margin-right: -10px;
    /* A soft edge on the side that has more to scroll to. The fade sizes follow the scroll position
       (a scroll-driven animation), and a column that does not scroll has no timeline, so no fade. */
    --fade-top: 0px;
    --fade-bottom: 0px;
    mask-image: linear-gradient(to bottom, transparent 0, #000 var(--fade-top), #000 calc(100% - var(--fade-bottom)), transparent 100%);
    animation: edge-fade linear both;
    animation-timeline: scroll(self block);
  }
  @property --fade-top {
    syntax: "<length>";
    inherits: false;
    initial-value: 0px;
  }
  @property --fade-bottom {
    syntax: "<length>";
    inherits: false;
    initial-value: 0px;
  }
  @keyframes edge-fade {
    0% {
      --fade-top: 0px;
      --fade-bottom: 28px;
    }
    6% {
      --fade-top: 28px;
    }
    94% {
      --fade-bottom: 28px;
    }
    100% {
      --fade-top: 28px;
      --fade-bottom: 0px;
    }
  }
  aside > :global(.col) > :global(*) {
    flex: none;
  }
  /* The last card fills what is left, so the column ends level with the preview. */
  aside > :global(.col) > :global(:last-child) {
    flex: 1 0 auto;
  }

  .btn {
    display: inline-grid;
    place-items: center;
    height: 32px;
    min-width: 36px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    color: var(--text);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition:
      background var(--fast) var(--ease),
      transform var(--med) var(--spring);
  }
  .btn:hover:not(:disabled) {
    background: var(--line-strong);
  }
  .btn:active:not(:disabled) {
    transform: scale(0.96);
  }
  .btn:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .btn.danger:hover:not(:disabled) {
    background: var(--rec-soft);
    color: var(--rec);
  }
  .btn.ic.play {
    min-width: 52px;
  }
  .btn.ic {
    min-width: 36px;
    padding: 0 6px;
  }
  .btn.help {
    min-width: 32px;
    padding: 0;
    border-radius: 50%;
  }
  /* Each group of buttons is one pill, so the toolbar reads as three clusters instead of a row of equal tiles. */
  .grp {
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 3px;
    border-radius: var(--radius-md);
    background: var(--surface-2);
  }
  .grp .btn {
    height: 30px;
    background: transparent;
    color: var(--text-2);
  }
  .grp .btn:hover:not(:disabled) {
    background: var(--surface-3);
    color: var(--text);
  }
  .grp .btn.ic.play {
    min-width: 48px;
    background: var(--text);
    color: var(--bg);
  }
  .grp .btn.ic.play:hover:not(:disabled) {
    background: var(--text);
    color: var(--bg);
    filter: brightness(0.88);
  }
  .grp .btn.danger:hover:not(:disabled) {
    background: var(--rec-soft);
    color: var(--rec);
  }

  .transport {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 12px var(--pad);
  }
  .btn.txt {
    display: inline-flex;
    gap: 6px;
    padding: 0 12px 0 9px;
    white-space: nowrap;
  }
  .btn :global(.ms) {
    pointer-events: none;
  }
  /* Narrow windows keep the icons and drop the words (the tooltips still say them). */
  @media (max-width: 1500px) {
    .btn.txt {
      padding: 0 8px;
    }
    .btn.txt .l {
      display: none;
    }
  }
  @media (max-width: 1100px) {
    .gap {
      width: 2px !important;
    }
    .tc {
      font-size: 18px !important;
    }
    .tc small {
      display: none;
    }
  }
  /* Short windows give a little of the toolbar's air back to the preview and the side panel. */
  @media (max-height: 800px) {
    .transport {
      padding-block: 8px;
    }
  }
  /* With the 4px row gap on both sides: 12px between button groups. */
  .gap {
    width: 6px;
  }
  .scope {
    min-width: 0;
    height: 26px;
    padding: 0 10px;
    overflow: hidden;
    border: 0;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border-radius: 999px;
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 12px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: pointer;
  }
  .sp {
    flex: 1;
  }
  .tc {
    margin-right: 6px;
    font: 500 20px var(--font-display);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .tc small {
    margin-left: 4px;
    color: var(--text-3);
    font-size: 13px;
    font-weight: 400;
  }
  .helpwrap {
    position: relative;
  }
  .pop {
    position: absolute;
    right: 0;
    bottom: calc(100% + 10px);
    z-index: 20;
    width: 420px;
    max-height: min(520px, 70vh);
    padding: 12px 16px 8px;
    overflow-y: auto;
    border-radius: var(--radius);
    background: var(--surface-solid);
    box-shadow:
      0 0 0 1px var(--line-strong),
      var(--shadow-menu);
    animation: pop var(--med) var(--spring);
  }
  .pop h3 {
    margin: 6px 0 6px;
    color: var(--text-2);
    font: 600 11.5px var(--font);
    letter-spacing: 0.04em;
    text-transform: uppercase;
  }
  .pop dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 14px;
    margin: 0 0 8px;
    font-size: 12.5px;
  }
  .pop dt {
    white-space: nowrap;
  }
  .pop dd {
    margin: 0;
    color: var(--text-2);
  }
  kbd {
    display: inline-block;
    min-width: 20px;
    margin-right: 3px;
    padding: 1px 6px;
    border-radius: 5px;
    background: var(--surface-3);
    color: var(--text-2);
    font: 600 11px var(--font);
    text-align: center;
  }
  .strip {
    min-width: 0;
    padding: 0 var(--pad) 12px;
  }
  .tlwrap {
    padding: 0 var(--pad) 24px;
  }
  .toast {
    position: absolute;
    left: 50%;
    top: 4px;
    z-index: 60;
    translate: -50% 0;
    max-width: calc(100vw - 40px);
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px 16px;
    border-radius: var(--radius-md);
    background: var(--surface-solid);
    box-shadow:
      0 0 0 1px var(--line-strong),
      var(--shadow-menu);
    font-size: 13px;
    animation: pop var(--med) var(--spring);
  }
  .toast .msg {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .toast .act {
    flex: none;
    height: 26px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    color: var(--accent-strong);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .toast .act:hover {
    background: var(--accent);
    color: var(--on-accent);
  }
  @keyframes pop {
    from {
      opacity: 0;
      translate: 0 8px;
    }
  }
  .toast {
    animation-name: toast;
  }
  @keyframes toast {
    from {
      opacity: 0;
      translate: -50% -8px;
    }
  }
</style>
