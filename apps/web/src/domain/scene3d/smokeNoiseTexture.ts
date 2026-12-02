import { Data3DTexture, DataTexture, LinearFilter, RedFormat, RepeatWrapping, RGFormat, UnsignedByteType } from 'three';

import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';

// Mean R/G while the installed 3D noise is loading.
const meanVolume = { edge: 1, data: Uint8Array.of(19, 38) };
const meanDither = { edge: 1, data: Uint8Array.of(128) };

export class SmokeNoiseTextures {
  readonly volume: Data3DTexture;
  readonly dither: DataTexture;

  constructor(atlas: UtilitySpriteAtlas | null) {
    const volume = atlas?.smokeNoise ?? meanVolume;
    this.volume = new Data3DTexture(volume.data, volume.edge, volume.edge, volume.edge);
    this.volume.format = RGFormat;
    this.volume.type = UnsignedByteType;
    this.volume.unpackAlignment = 1;
    this.volume.magFilter = this.volume.minFilter = LinearFilter;
    this.volume.wrapS = this.volume.wrapT = this.volume.wrapR = RepeatWrapping;
    this.volume.needsUpdate = true;

    const dither = atlas?.smokeDither ?? meanDither;
    this.dither = new DataTexture(dither.data, dither.edge, dither.edge, RedFormat);
    this.dither.needsUpdate = true;
  }

  dispose(): void {
    this.volume.dispose();
    this.dither.dispose();
  }
}
