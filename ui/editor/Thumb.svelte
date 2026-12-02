<script lang="ts">
  // A piece's first frame. Waits briefly before asking, so dragging an edge does not request a
  // thumbnail for every frame it passes; the old picture stays until the new one is ready.
  import { loadThumb } from "./thumbs";

  let { path, frame, fps, color }: { path: string; frame: number; fps: number; color: string } = $props();
  let url = $state<string | null>(null);

  $effect(() => {
    const [p, f, r] = [path, frame, fps];
    let live = true;
    const timer = setTimeout(() => {
      void loadThumb(p, f, r).then((u) => {
        if (live && u) url = u;
      });
    }, 180);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
</script>

<span class="th" style:--c={color}>
  {#if url}<img src={url} alt="" draggable="false" />{/if}
</span>

<style>
  .th {
    display: block;
    width: 100%;
    aspect-ratio: 16 / 9;
    overflow: hidden;
    border-radius: 6px 6px 0 0;
    background: color-mix(in srgb, var(--c) 22%, var(--surface-2));
  }
  img {
    display: block;
    width: 100%;
    height: 100%;
    object-fit: cover;
    pointer-events: none;
  }
</style>
