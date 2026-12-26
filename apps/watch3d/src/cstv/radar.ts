import type { MapManifestEntry, Vec3 } from '../types/sandbox';

export interface RadarSurface {
  mask: ImageData;
  bounds: NonNullable<MapManifestEntry['navMaskBounds']>;
  split?: number;
}

// Project both navigation coverage and demo entities into one north-up square.
export function radarMap(bounds: RadarSurface['bounds']) {
  const [left, bottom, right, top] = bounds;
  const width = right - left, height = top - bottom;
  const scale = 448 / Math.max(width, height);
  const x = (512 - width * scale) / 2, y = (512 - height * scale) / 2;
  return {
    x, y, width: width * scale, height: height * scale, scale,
    point: (v: Vec3) => [x + (v.x - left) * scale, y + (top - v.y) * scale] as const,
  };
}
