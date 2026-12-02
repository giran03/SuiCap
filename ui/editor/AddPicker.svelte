<script lang="ts">
  // Picker for adding library clips to the project: video clips, newest first, several at once. They go
  // in oldest first, so continuous-mode segments of one session line up in order.
  import { onMount } from "svelte";
  import { api, errorText, type ClipEntry } from "../api";
  import { ed } from "./editor-state.svelte";
  import { formatBytes } from "./time";

  let { onclose }: { onclose: () => void } = $props();

  let clips = $state<ClipEntry[]>([]);
  let loaded = $state(false);
  let error = $state("");
  let picked = $state<Set<string>>(new Set());
  let dialog = $state<HTMLDivElement>();
  let busy = $state(false);

  const when = (t: number) => new Date(t * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" });

  onMount(() => {
    const before = document.activeElement as HTMLElement | null;
    api
      .clipsList()
      .then((all) => (clips = all.filter((c) => c.kind === "video").sort((a, b) => b.modified - a.modified)))
      .catch((e) => (error = errorText(e)))
      .finally(() => {
        loaded = true;
        dialog?.focus();
      });
    return () => before?.focus?.();
  });

  function toggle(path: string) {
    const next = new Set(picked);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    picked = next;
  }

  async function add() {
    if (!picked.size || busy) return;
    busy = true;
    const paths = clips.filter((c) => picked.has(c.path)).sort((a, b) => a.modified - b.modified || a.path.localeCompare(b.path)).map((c) => c.path);
    try {
      await ed.addFiles(await api.editorOpen(paths));
      onclose();
    } catch (e) {
      error = errorText(e);
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onclose();
    } else if (e.key === "Tab" && dialog) {
      const items = [...dialog.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)")];
      if (!items.length) return;
      const first = items[0];
      const last = items[items.length - 1];
      if (e.shiftKey && document.activeElement === first) (e.preventDefault(), last.focus());
      else if (!e.shiftKey && document.activeElement === last) (e.preventDefault(), first.focus());
    }
  }
</script>

<svelte:window onkeydowncapture={onKey} />

<div class="scrim" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && onclose()}>
  <div class="dlg" bind:this={dialog} role="dialog" aria-modal="true" aria-labelledby="add-title" tabindex="-1">
    <h2 id="add-title">Add clips</h2>
    <p class="sub">Pick video clips from the library. They are added after the current pieces, oldest first.</p>
    {#if error}<p class="fail" role="alert">{error}</p>{/if}
    <div class="list" role="group" aria-label="Library clips">
      {#each clips as c (c.path)}
        <label class="row" class:on={picked.has(c.path)}>
          <input type="checkbox" checked={picked.has(c.path)} onchange={() => toggle(c.path)} />
          <span class="nm">
            <b title={c.path}>{c.name}</b>
            <small>{c.app ? `${c.app} · ` : ""}{when(c.modified)}</small>
          </span>
          <span class="sz">{formatBytes(c.size)}</span>
        </label>
      {:else}
        <p class="none">{loaded ? "No video clips in the library yet." : "Loading the library…"}</p>
      {/each}
    </div>
    <div class="acts">
      <button class="btn" onclick={onclose}>Cancel</button>
      <button class="btn primary" disabled={!picked.size || busy} onclick={add}>
        {picked.size ? `Add ${picked.size} ${picked.size === 1 ? "clip" : "clips"}` : "Add"}
      </button>
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: grid;
    place-items: center;
    background: rgb(0 0 0 / 0.5);
    animation: fade var(--med) var(--ease);
  }
  .dlg {
    display: flex;
    flex-direction: column;
    width: min(560px, calc(100vw - 40px));
    max-height: min(560px, calc(100vh - 60px));
    padding: 18px 18px 14px;
    border-radius: var(--radius);
    background: var(--surface-solid);
    box-shadow:
      0 0 0 1px var(--line-strong),
      var(--shadow-menu);
    animation: rise var(--med) var(--spring);
  }
  .dlg:focus {
    outline: none;
  }
  h2 {
    margin: 0 0 2px;
    font: 600 17px var(--font-display);
  }
  .sub {
    margin: 0 0 10px;
    color: var(--text-3);
    font-size: 12.5px;
  }
  .fail {
    margin: 0 0 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: 12.5px;
  }
  .list {
    flex: 1;
    min-height: 120px;
    overflow-y: auto;
    border-radius: var(--radius-md);
    background: var(--surface);
    box-shadow: inset 0 0 0 1px var(--line);
  }
  .none {
    margin: 0;
    padding: 16px;
    color: var(--text-3);
    font-size: 13px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 12px;
    cursor: pointer;
  }
  .row:hover {
    background: var(--surface-2);
  }
  .row.on {
    background: var(--accent-soft);
  }
  .row input {
    flex: none;
    width: 16px;
    height: 16px;
    accent-color: var(--accent);
  }
  .nm {
    display: grid;
    flex: 1;
    min-width: 0;
  }
  .nm b {
    overflow: hidden;
    font-size: 13px;
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nm small {
    color: var(--text-3);
    font-size: 11.5px;
  }
  .sz {
    color: var(--text-3);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 12px;
  }
  .btn {
    height: 34px;
    padding: 0 16px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--surface-3);
    color: var(--text);
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
  }
  .btn:hover:not(:disabled) {
    background: var(--line-strong);
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.primary:hover:not(:disabled) {
    background: var(--accent-strong);
  }
  .btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
  @keyframes fade {
    from {
      opacity: 0;
    }
  }
  @keyframes rise {
    from {
      opacity: 0;
      transform: translateY(10px) scale(0.98);
    }
  }
</style>
