import type { RenderQuality } from '../types/sandbox';

export const TIERS = {
  low:    { dpr: 1,    shadow: 1024, anisotropy: 2,        samples: 0, bloom: 0, dof: 0 },
  medium: { dpr: 1.25, shadow: 2048, anisotropy: 4,        samples: 0, bloom: 3, dof: 0 },
  high:   { dpr: 1.75, shadow: 2048, anisotropy: 8,        samples: 4, bloom: 5, dof: 8 },
  ultra:  { dpr: 2.5,  shadow: 4096, anisotropy: Infinity, samples: 4, bloom: 5, dof: 16 },
} satisfies Record<RenderQuality, Record<string, number>>;
