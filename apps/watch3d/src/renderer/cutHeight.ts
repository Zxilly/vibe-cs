import type { MapManifestEntry } from '../types/sandbox';

export const DEFAULT_CUT_HEIGHT = 5.9;
export const MIN_CUT_HEIGHT = 1;
export const MAX_CUT_HEIGHT = 11;

// Use the same Source-unit scale as the native renderer's collision world.
export function cutSourceUnits(meters: number) {
  return meters / 0.0254;
}

// Navigation polygons stop at the wall faces. Extend the nearest floor
// height outwards for the cut while keeping exact coverage in R. Alpha
// holds the distance from play in Source units and trims disconnected
// scenery. The two axis sweeps are performed once per map.
export function expandCutArea(
  { width, height, data }: Pick<ImageData, 'width' | 'height' | 'data'>,
  [minX, minY, maxX, maxY]: NonNullable<MapManifestEntry['navMaskBounds']>,
) {
  const dx = Math.round((maxX - minX) / width);
  const dy = Math.round((maxY - minY) / height);
  function spread(dst: number, src: number, step: number) {
    const distance = data[src + 3] + step;
    if (distance >= data[dst + 3]) return;
    data[dst + 1] = data[src + 1];
    data[dst + 2] = data[src + 2];
    data[dst + 3] = distance;
  }
  const stride = width * 4;
  for (let row = 0; row < data.length; row += stride) {
    for (let i = row; i < row + stride; i += 4) {
      data[i + 3] = data[i] ? 0 : 255;
      if (i > row) spread(i, i - 4, dx);
    }
    for (let i = row + stride - 8; i >= row; i -= 4) spread(i, i + 4, dx);
  }
  for (let i = stride; i < data.length; i += 4) spread(i, i - stride, dy);
  for (let i = data.length - stride - 4; i >= 0; i -= 4) spread(i, i + stride, dy);
}
