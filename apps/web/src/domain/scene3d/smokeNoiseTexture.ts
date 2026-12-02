import { Data3DTexture, LinearFilter, RepeatWrapping, RGFormat, UnsignedByteType } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';

// While the local particle assets load, use the mean R/G of the installed volume.
const meanTexel = Uint8Array.of(19, 38);

export function createSmokeNoise(atlas: UtilitySpriteAtlas | null): Data3DTexture {
  const { data, edge } = atlas?.smokeNoise ?? { data: meanTexel, edge: 1 };
  const texture = new Data3DTexture(data, edge, edge, edge);
  texture.format = RGFormat;
  texture.type = UnsignedByteType;
  texture.unpackAlignment = 1;
  texture.magFilter = texture.minFilter = LinearFilter;
  texture.wrapS = texture.wrapT = texture.wrapR = RepeatWrapping;
  texture.needsUpdate = true;
  return texture;
}
