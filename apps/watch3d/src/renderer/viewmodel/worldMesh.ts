import {
  BufferAttribute, BufferGeometry, DataTexture, DoubleSide, FrontSide, Group,
  LinearFilter, LinearMipmapLinearFilter, Mesh, MeshStandardNodeMaterial, Object3D,
  RepeatWrapping, SRGBColorSpace,
} from 'three/webgpu';
import { materialColor, texture as sample } from 'three/tsl';
import { ACTOR_SHADOW_LAYER } from '../quality.ts';
import { disposeTree } from '../resources.ts';
import { finishMaterial, type FinishSurface } from './stickerFinish.ts';
import { equipmentLighting, type FinishLighting } from './equipmentLighting.ts';

type Size = [number, number] | null;
type XYZ = [number, number, number];
type Surface = FinishSurface & FinishLighting & {
  color: Size; normal: Size; orm: Size; tint: [number, number, number]; metal: number;
  opacity: number; cutoff: number; transparent: boolean; twoSided: boolean; metalFromAlpha: boolean;
};
type WorldHeader = {
  vertices: number;
  indices: number;
  world: { min: XYZ; max: XYZ; dimensions: XYZ; hand: XYZ };
  draws: { first_index: number; index_count: number; material: number }[];
  materials: Surface[];
};

export interface WorldModel {
  scene: Group;
  min: XYZ;
  max: XYZ;
  dimensions: XYZ;
  hand: XYZ;
  bytes: number;
  dispose(): void;
}

/** Parses a static third-person WorldAgent or WorldWeapon buffer produced by
 * the Watch3D WASM compositor into the same Group + hand marker layout used
 * by `Operator` and `HeldItem`. */
export function parseWorldModel(buffer: ArrayBuffer): WorldModel {
  const bytes = buffer.byteLength;
  const length = new DataView(buffer).getUint32(0, true);
  if (length > 1024 * 1024 || length % 4) throw new Error('Invalid world mesh header');
  const header: WorldHeader = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 4, length)));
  const { vertices: n, indices, world } = header;
  if (!(n > 0 && indices > 0 && world)) throw new Error('Empty world mesh');
  let offset = 4 + length;
  const take = (size: number) => {
    const start = offset;
    offset += size;
    if (!Number.isSafeInteger(size) || size <= 0 || offset > buffer.byteLength) {
      throw new Error('Invalid world draw buffer');
    }
    return start;
  };

  const geometry = new BufferGeometry();
  const attr = (key: string, width: number) => {
    const a = new Float32Array(buffer, take(n * width * 4), n * width);
    geometry.setAttribute(key, new BufferAttribute(a, width));
  };
  attr('position', 3);
  attr('normal', 3);
  attr('uv', 2);
  geometry.setIndex(new BufferAttribute(new Uint32Array(buffer, take(indices * 4), indices), 1));
  for (const draw of header.draws) {
    if (!header.materials[draw.material] || draw.first_index < 0 || draw.index_count < 0 ||
        draw.first_index + draw.index_count > indices) {
      throw new Error('Invalid world draw group');
    }
    geometry.addGroup(draw.first_index, draw.index_count, draw.material);
  }

  const texture = (size: Size) => {
    if (!size) return null;
    const [w, h] = size;
    const byteLen = w * h * 4;
    const map = new DataTexture(new Uint8Array(buffer, take(byteLen), byteLen), w, h);
    map.wrapS = map.wrapT = RepeatWrapping;
    map.generateMipmaps = true;
    map.minFilter = LinearMipmapLinearFilter;
    map.magFilter = LinearFilter;
    map.anisotropy = 4;
    map.needsUpdate = true;
    return map;
  };

  const materials = header.materials.map(m => {
    const map = texture(m.color);
    if (map) map.colorSpace = SRGBColorSpace;
    const normalMap = texture(m.normal);
    const orm = texture(m.orm);
    const material = new MeshStandardNodeMaterial({
      map, normalMap, aoMap: orm, metalnessMap: orm, roughnessMap: orm,
      metalness: orm ? 1 : m.metal, roughness: orm ? 1 : .75,
      transparent: m.transparent, depthWrite: !m.transparent,
      alphaTest: m.cutoff, opacity: m.opacity, side: m.twoSided ? DoubleSide : FrontSide,
    });
    material.color.fromArray(m.tint);
    if (m.metalFromAlpha && map) {
      material.metalnessNode = sample(map).a;
      material.colorNode = materialColor.rgb;
    }
    finishMaterial(m, texture, material);
    equipmentLighting(material, m);
    return material;
  });
  if (offset !== buffer.byteLength) throw new Error('Unexpected world mesh trailing data');

  const mesh = new Mesh(geometry, materials);
  mesh.castShadow = mesh.receiveShadow = true;
  mesh.layers.enable(ACTOR_SHADOW_LAYER);

  const hand = new Object3D();
  hand.name = 'hand';
  hand.position.set(world.hand[0], world.hand[2], -world.hand[1]);

  const scene = new Group();
  scene.add(mesh, hand);
  return {
    scene,
    min: world.min,
    max: world.max,
    dimensions: world.dimensions,
    hand: world.hand,
    bytes,
    dispose() {
      disposeTree(scene);
    },
  };
}
