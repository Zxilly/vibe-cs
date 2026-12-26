import type { MapManifestEntry, Vec3 } from '../types/sandbox';

export interface RadarSurface {
  mask: ImageData;
  bounds: NonNullable<MapManifestEntry['navMaskBounds']>;
  overview?: MapManifestEntry['radarPos'];
  split?: number;
}

// Project both navigation coverage and demo entities into one north-up square.
export function radarMap(bounds: RadarSurface['bounds'], overview?: RadarSurface['overview']) {
  const [left, bottom, right, top] = bounds;
  const width = right - left, height = top - bottom;
  // Map overview coordinates are defined at 1024 px, independently of how
  // much padding was baked into the navigation mask or the cutaway.
  const scale = overview ? .5 / overview.scale : 448 / Math.max(width, height);
  const x = overview ? (left - overview.posX) * scale : (512 - width * scale) / 2;
  const y = overview ? (overview.posY - top) * scale : (512 - height * scale) / 2;
  return {
    x, y, width: width * scale, height: height * scale, scale,
    point: (v: Vec3) => [x + (v.x - left) * scale, y + (top - v.y) * scale] as const,
  };
}
