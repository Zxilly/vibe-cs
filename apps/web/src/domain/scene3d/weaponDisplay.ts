import { CanvasTexture, DataTexture, RGBAFormat, SRGBColorSpace, UnsignedByteType, type Mesh } from 'three';
import { texture, uniform } from 'three/tsl';

import type { SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayInventoryItem } from '../../shared/desktop/generated/ReplayInventoryItem';
import { STAT_TRAK_COUNT_ATTRIBUTE } from './playerLooks';
import {
  createPlayerMaterial, type PlayerLightingUniforms, type PlayerNodeMaterial, type PlayerTextureLookup,
  type ViewmodelLightingUniforms, type WeaponDisplayUniformNodes,
} from './playerMaterials';

const WEAPON_DISPLAY_CONFIG = {
  maxStatTrakCount: 999_999,
  nameTag: {
    canvasSize: 512,
    textColor: 'rgb(230, 219, 197)',
    font: '600 34px sans-serif',
    textAlign: 'center',
    textBaseline: 'middle',
    centerX: 256,
    baselineY: 43,
    maxWidth: 448,
  },
} as const;

const FALLBACK_NAMETAG_TEXTURE = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
FALLBACK_NAMETAG_TEXTURE.needsUpdate = true;

interface DisplayResources {
  readonly materials: readonly PlayerNodeMaterial[];
  readonly texture: PlayerTextureLookup;
}

export interface WeaponDisplay {
  readonly uniforms: WeaponDisplayUniformNodes;
  readonly materials: readonly PlayerNodeMaterial[];
  canvasTexture: CanvasTexture | null;
  text: string | null;
}

export function attachWeaponDisplay(
  model: SkinnedModel, mesh: Mesh, resources: DisplayResources, lighting: PlayerLightingUniforms,
  viewmodel?: ViewmodelLightingUniforms,
): WeaponDisplay | null {
  if (!model.materials.some((material) => material.label !== null)) return null;
  const uniforms: WeaponDisplayUniformNodes = {
    statTrakCount: uniform(0),
    nameTagText: texture(FALLBACK_NAMETAG_TEXTURE),
    hasNameTagText: uniform(false),
  };
  const materials: PlayerNodeMaterial[] = [];
  mesh.material = model.materials.map((material, index) => {
    if (material.label === null) return resources.materials[index]!;
    const displayMaterial = createPlayerMaterial(material, resources.texture, lighting, uniforms, viewmodel, true);
    materials.push(displayMaterial);
    return displayMaterial;
  });
  return { uniforms, materials, canvasTexture: null, text: null };
}

export function updateWeaponDisplay(display: WeaponDisplay | null, item: ReplayInventoryItem | undefined): void {
  if (display === null) return;
  const { statTrakCount, nameTagText, hasNameTagText } = display.uniforms;
  const count = item?.attributes.find(([attribute]) => attribute === STAT_TRAK_COUNT_ATTRIBUTE)?.[1] ?? 0;
  statTrakCount.value = Math.min(WEAPON_DISPLAY_CONFIG.maxStatTrakCount, count);
  const text = item?.name ?? null;
  if (text === display.text) return;
  display.text = text;
  hasNameTagText.value = false;
  if (text === null) return;
  const { nameTag } = WEAPON_DISPLAY_CONFIG;
  let canvasTex = display.canvasTexture;
  const canvas: HTMLCanvasElement = canvasTex === null ? document.createElement('canvas') : canvasTex.image;
  canvas.width = nameTag.canvasSize;
  canvas.height = nameTag.canvasSize;
  const context = canvas.getContext('2d');
  if (context === null) return;
  // The installed plaque's color atlas has a blank strip above the printed
  // serial and a shared UV layout for both weapon body variants.
  context.fillStyle = nameTag.textColor;
  context.font = nameTag.font;
  context.textAlign = nameTag.textAlign;
  context.textBaseline = nameTag.textBaseline;
  context.fillText(text, nameTag.centerX, nameTag.baselineY, nameTag.maxWidth);
  if (canvasTex === null) {
    canvasTex = new CanvasTexture(canvas);
    canvasTex.flipY = false;
    canvasTex.colorSpace = SRGBColorSpace;
    display.canvasTexture = canvasTex;
    nameTagText.value = canvasTex;
  }
  canvasTex.needsUpdate = true;
  hasNameTagText.value = true;
}

export function disposeWeaponDisplay(display: WeaponDisplay | null): void {
  if (display === null) return;
  for (const material of display.materials) material.dispose();
  display.canvasTexture?.dispose();
  display.canvasTexture = null;
  display.uniforms.nameTagText.value = FALLBACK_NAMETAG_TEXTURE;
  display.uniforms.hasNameTagText.value = false;
}
