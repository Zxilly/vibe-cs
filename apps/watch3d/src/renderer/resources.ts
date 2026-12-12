import {
  BufferGeometry, CanvasTexture, InstancedMesh, Material, Object3D, SkinnedMesh,
  Sprite, SRGBColorSpace, Texture,
} from 'three';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';

export function paintedTexture(width: number, height: number, paint: (ctx: CanvasRenderingContext2D) => void) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('Canvas 2D unavailable');
  paint(ctx);
  const texture = new CanvasTexture(canvas);
  texture.colorSpace = SRGBColorSpace;
  return texture;
}

export function radialTexture() {
  return paintedTexture(128, 128, (ctx) => {
    const gradient = ctx.createRadialGradient(64, 64, 0, 64, 64, 64);
    gradient.addColorStop(0, '#ffffffff');
    gradient.addColorStop(.46, '#ffffff80');
    gradient.addColorStop(1, '#ffffff00');
    ctx.fillStyle = gradient;
    ctx.fillRect(0, 0, 128, 128);
  });
}

export function materialsOf(object: Object3D): Material[] {
  if (!('material' in object)) return [];
  const material = object.material;
  return Array.isArray(material) ? material : material instanceof Material ? [material] : [];
}

// Shared geometry, materials and images are common in both GLBs and pooled overlays.
export function disposeTree(...roots: Object3D[]) {
  const resources = new Set<BufferGeometry | Material | Texture>();
  for (const root of roots) {
    root.traverse((object) => {
      if (object instanceof CSS2DObject) object.element.remove();
      if (object instanceof InstancedMesh) object.dispose();
      if (object instanceof SkinnedMesh) object.skeleton.dispose();
      if ('geometry' in object && object.geometry instanceof BufferGeometry && !(object instanceof Sprite)) {
        resources.add(object.geometry);
      }
      for (const material of materialsOf(object)) {
        if (resources.has(material)) continue;
        resources.add(material);
        for (const value of Object.values(material)) {
          if (value instanceof Texture) resources.add(value);
        }
      }
    });
    root.removeFromParent();
  }
  for (const resource of resources) {
    if (resource instanceof Texture && resource.image instanceof ImageBitmap) resource.image.close();
    resource.dispose();
  }
}
