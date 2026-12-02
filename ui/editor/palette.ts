/** One colour per source, so pieces from the same recording share a hue everywhere. */
const HUES = [210, 28, 150, 320, 55, 270, 180, 0];

export function sourceColor(index: number): string {
  const i = Math.max(0, index);
  const hue = HUES[i % HUES.length];
  // After the first lap shift lightness a little so a ninth source is not identical to the first.
  const lightness = 58 - Math.min(2, Math.floor(i / HUES.length)) * 7;
  return `hsl(${hue} 68% ${lightness}%)`;
}
