import { CanvasTexture, SRGBColorSpace, type IUniform, type Mesh, type MeshBasicMaterial } from 'three';

import type { SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayInventoryItem } from '../../shared/desktop/generated/ReplayInventoryItem';
import { STAT_TRAK_COUNT_ATTRIBUTE } from './playerLooks';
import { createPlayerMaterial, type PlayerLightingUniforms, type PlayerTextureLookup, type ViewmodelLightingUniforms } from './playerMaterials';

interface DisplayResources {
  readonly materials: readonly MeshBasicMaterial[];
  readonly texture: PlayerTextureLookup;
}

export interface WeaponDisplay {
  readonly uniforms: {
    readonly statTrakCount: IUniform<number>;
    readonly nameTagText: IUniform<CanvasTexture | null>;
    readonly hasNameTagText: IUniform<boolean>;
  };
  readonly materials: readonly MeshBasicMaterial[];
  text: string | null;
}

export function attachWeaponDisplay(
  model: SkinnedModel, mesh: Mesh, resources: DisplayResources, lighting: PlayerLightingUniforms,
  viewmodel?: ViewmodelLightingUniforms,
): WeaponDisplay | null {
  if (!model.materials.some((material) => material.label !== null)) return null;
  const uniforms: WeaponDisplay['uniforms'] = {
    statTrakCount: { value: 0 },
    nameTagText: { value: null },
    hasNameTagText: { value: false },
  };
  const materials: MeshBasicMaterial[] = [];
  mesh.material = model.materials.map((material, index) => {
    if (material.label === null) return resources.materials[index]!;
    const displayMaterial = createPlayerMaterial(material, resources.texture, lighting, uniforms, viewmodel, true);
    materials.push(displayMaterial);
    return displayMaterial;
  });
  return { uniforms, materials, text: null };
}

export function updateWeaponDisplay(display: WeaponDisplay | null, item: ReplayInventoryItem | undefined): void {
  if (display === null) return;
  const { statTrakCount, nameTagText, hasNameTagText } = display.uniforms;
  const count = item?.attributes.find(([attribute]) => attribute === STAT_TRAK_COUNT_ATTRIBUTE)?.[1] ?? 0;
  statTrakCount.value = Math.min(999_999, count);
  const text = item?.name ?? null;
  if (text === display.text) return;
  display.text = text;
  hasNameTagText.value = false;
  if (text === null) return;
  let texture = nameTagText.value;
  const canvas: HTMLCanvasElement = texture === null ? document.createElement('canvas') : texture.image;
  canvas.width = 512;
  canvas.height = 512;
  const context = canvas.getContext('2d');
  if (context === null) return;
  // The installed plaque's color atlas has a blank strip above the printed
  // serial and a shared UV layout for both weapon body variants.
  context.fillStyle = 'rgb(230, 219, 197)';
  context.font = '600 34px sans-serif';
  context.textAlign = 'center';
  context.textBaseline = 'middle';
  context.fillText(text, 256, 43, 448);
  if (texture === null) {
    texture = new CanvasTexture(canvas);
    texture.flipY = false;
    texture.colorSpace = SRGBColorSpace;
    nameTagText.value = texture;
  }
  texture.needsUpdate = true;
  hasNameTagText.value = true;
}

export function disposeWeaponDisplay(display: WeaponDisplay | null): void {
  if (display === null) return;
  for (const material of display.materials) material.dispose();
  display.uniforms.nameTagText.value?.dispose();
}
