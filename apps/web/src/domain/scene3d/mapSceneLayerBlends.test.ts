import { DataTexture, type Texture } from 'three';
import { describe, expect, it } from 'vitest';

import type { MapBlend } from '../../data/vmsc/blends';
import { blendDefines, blendUniforms } from './mapSceneLayerBlends';
import type { SurfacePass } from './mapSceneMaterials';

type HeightBlend = Extract<MapBlend, { kind: 'height' }>;
type Layer = HeightBlend['layers'][number];

const IDENTITY = [1, 0, 0, 0, 1, 0] as const;
const SAME = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] as const;
const layer = (texture: number, extra: Partial<Layer> = {}): Layer => ({
  texture, height: texture + 10, uvSet: 1, uv: IDENTITY, correct: null, tinted: SAME, tintMask: [2, 0.5], modelTint: true,
  vertexColorMode: 1, heightScale: 1, heightZero: 0.5, heightLodBias: 0, softness: 0.1, maskWithHeight: 0, underlying: 1,
  colorOverlay: 0, colorReplace: 1, normalReplace: 1, facing: null, effects: null, ...extra,
});
const blend = (layers: HeightBlend['layers']): HeightBlend => ({
  // One layer alone never takes the new blending.
  kind: 'height', newBlending: layers.length > 1, colorTint: [1, 1, 1], modelTintAmount: 1, softnessAtRange: 1, layers, overlay: null,
});

/** Height textures (indices 10 and up) carry one more level per index; colours carry one. */
const pass = {
  texture: (index: number): Texture => {
    const texture = new DataTexture(new Uint8Array(4), 1, 1);
    texture.mipmaps = Array.from({ length: index >= 10 ? index - 8 : 1 }, () => ({ data: new Uint8Array(4), width: 1, height: 1 }));
    return texture;
  },
} as unknown as SurfacePass;

const values = (uniforms: ReturnType<typeof blendUniforms>, name: string) => Array.from(uniforms[name]!.value as ArrayLike<number>);

describe('height blend uniforms', () => {
  it('pack the seams of the layers that have them, and none for the others', () => {
    const colorize = {
      border: { spread: 0.3, softness: 0.2, offset: 0.1, tint: [0.5, 0.25, 1] as const, layerAmount: [1, 0.5] as const, tintMask: true, mode: 'colorize' as const },
      bevel: { spread: 0.15, softness: 0.1, offset: 0, strength: -0.5, curve: 0.3, layerAmount: [0.75, 1] as const },
    };
    const uniforms = blendUniforms(blend([layer(0), layer(1, { normalReplace: 0.25 }), layer(2, { effects: colorize })]), pass);
    expect(values(uniforms, 'seamBorder')).toEqual([0, 0, 0, 0, 0.3, 0.2, 0.1, 3].map(Math.fround));
    expect(values(uniforms, 'seamTint')).toEqual([1, 1, 1, 0, 0.5, 0.25, 1, 1]);
    expect(values(uniforms, 'seamAmount')).toEqual([0, 0, 0, 0, 1, 0.5, 0.75, 1]);
    expect(values(uniforms, 'seamBevel')).toEqual([0, 0, 0, 0, 0.15, 0.1, 0, -0.5].map(Math.fround));
    // A layer without effects still covers the bevels below it.
    expect(uniforms['normalReplace']!.value).toEqual([0.25, 1]);
    expect(blendDefines(blend([layer(0), layer(1), layer(2, { effects: colorize })]), true)).toMatchObject({ MAP_LAYERS: 3, MAP_BLEND_EFFECTS: '' });
  });

  it('count height levels from the game texture, down to its last', () => {
    const uniforms = blendUniforms(blend([layer(0, { heightLodBias: 2 }), layer(1)]), pass);
    // Layer 1's height has 2 shipped levels, layer 2's 3; a missing layer 3 has none.
    expect(values(uniforms, 'heightLod')).toEqual([2, 3, 0, 2, 0, 0]);
    expect(values(uniforms, 'layerMask')).toEqual([2, 0.5, 1, 2, 0.5, 1, 0, 0, 0]);
  });

  it('project when a layer or the overlay reads set 0', () => {
    expect(blendDefines(blend([layer(0)]), true)).toEqual({ MAP_BLEND_HEIGHT: '', MAP_LAYERS: 1, MAP_LAYER_UVS: '' });
    expect(blendDefines(blend([layer(0), layer(1, { uvSet: 0 })]), true)).toHaveProperty('MAP_BIPLANAR', '');
  });
});
