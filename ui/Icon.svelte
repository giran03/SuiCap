<script lang="ts">
  // A Material Symbols glyph by name (https://fonts.google.com/icons), weight 200 unless told otherwise.
  let { name, size = 20, fill = false, weight = 200 }: { name: string; size?: number; fill?: boolean; weight?: number } = $props();
</script>

<span class="ms" class:fill style:font-size="{size}px" style:font-weight={weight} aria-hidden="true">{name}</span>
