import {
  BufferAttribute, BufferGeometry, DataTexture, DoubleSide, FrontSide, LinearFilter, LinearMipmapLinearFilter,
  MeshStandardNodeMaterial, RepeatWrapping, Skeleton, SkinnedMesh, SRGBColorSpace, type Object3D,
} from 'three/webgpu';
import { disposeTree } from '../resources.ts';
import { materialColor, texture as sample } from 'three/tsl';
import { finishMaterial, type FinishSurface } from './stickerFinish.ts';
import { equipmentLighting, type FinishLighting } from './equipmentLighting.ts';
import { CharmSwing, type CharmMount } from './charmSwing.ts';

type Size = [number, number] | null;
type Surface = FinishSurface & FinishLighting & {
  color: Size; normal: Size; orm: Size; tint: [number, number, number]; metal: number;
  opacity: number; cutoff: number; transparent: boolean; twoSided: boolean; metalFromAlpha: boolean;
};
type Header = {
  vertices: number; indices: number; tangents: boolean; bones: string[];
  charm: CharmMount | null;
  draws: { first_index: number; index_count: number; material: number }[];
  materials: Surface[];
};

// Keep only geometry and material buffers across switches. Bones belong to
// the animated GLB, so never retain its skeleton in an inactive cache entry.
export class AppearanceMesh {
  readonly mesh: SkinnedMesh<BufferGeometry, MeshStandardNodeMaterial[]>;
  readonly bytes: number;
  private readonly joints: (string | undefined)[];
  private readonly mount: CharmMount | null;
  charm?: CharmSwing;
  private original?: Object3D;

  constructor(buffer: ArrayBuffer) {
    this.bytes = buffer.byteLength;
    const length = new DataView(buffer).getUint32(0, true);
    if (length > 1024 * 1024 || length % 4) throw new Error('Invalid appearance header');
    const header: Header = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 4, length)));
    const { vertices: n, indices, bones } = header;
    if (!(n > 0 && indices > 0 && bones.length > 0 && bones.length <= 256)) {
      throw new Error('Empty appearance geometry');
    }
    let offset = 4 + length;
    const take = (size: number) => {
      const start = offset;
      offset += size;
      if (!Number.isSafeInteger(size) || size <= 0 || offset > buffer.byteLength) throw new Error('Invalid draw buffer');
      return start;
    };
    const geometry = new BufferGeometry();
    const attr = (key: string, width: number) => {
      const a = new Float32Array(buffer, take(n * width * 4), n * width);
      geometry.setAttribute(key, new BufferAttribute(a, width));
    };
    attr('position', 3);
    attr('normal', 3);
    if (header.tangents) attr('tangent', 4);
    attr('uv', 2);
    const joints = new Uint8Array(buffer, take(n * 4), n * 4);
    const weights = new Uint8Array(buffer, take(n * 4), n * 4);
    const used = new Set<number>();
    for (let i = 0; i < joints.length; i++) {
      if (weights[i]) {
        if (joints[i] >= bones.length) throw new Error('Invalid skin index');
        used.add(joints[i]);
      } else joints[i] = 0;
    }
    this.joints = bones.map((name, i) => used.has(i) ? name : undefined);
    this.mount = header.charm;
    if (this.mount) {
      const { index, parent } = this.mount;
      if (!bones[parent] || parent >= index || !used.has(index)) throw new Error('Invalid charm mount');
      // Resolve the parent in the GLB. The charm itself belongs to this
      // appearance only and replaces this slot when the skeleton is bound.
      this.joints[index] = bones[parent];
    }
    geometry.setAttribute('skinIndex', new BufferAttribute(joints, 4));
    geometry.setAttribute('skinWeight', new BufferAttribute(weights, 4, true));
    geometry.setIndex(new BufferAttribute(new Uint32Array(buffer, take(indices * 4), indices), 1));
    for (const draw of header.draws) {
      if (!header.materials[draw.material] || draw.first_index < 0 || draw.index_count < 0 ||
          draw.first_index + draw.index_count > indices) throw new Error('Invalid draw group');
      geometry.addGroup(draw.first_index, draw.index_count, draw.material);
    }
    const texture = (size: Size) => {
      if (!size) return null;
      const [w, h] = size;
      const bytes = w * h * 4;
      const map = new DataTexture(new Uint8Array(buffer, take(bytes), bytes), w, h);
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
    if (offset !== buffer.byteLength) throw new Error('Unexpected appearance data');
    this.mesh = new SkinnedMesh(geometry, materials);
    this.mesh.frustumCulled = false;
  }

  attach(root: Object3D, part: 'Weapon' | 'Arms') {
    if (this.mesh.parent === root) return true;
    this.detach();
    const original = root.getObjectByName(part);
    if (!original || original.parent !== root) return false;
    const base = original instanceof SkinnedMesh ? original : original.children[0];
    if (!(base instanceof SkinnedMesh)) return false;
    const prefix = part === 'Arms' ? 'arm_' : 'wpn_';
    const source = base.skeleton;
    const index = new Map(source.bones.map((bone, i) => [bone.name, i]));
    const palette = this.joints.map(name => name ? index.get(prefix + name) ?? -1 : 0);
    if (palette.includes(-1)) return false;
    const skeleton = new Skeleton(palette.map(i => source.bones[i]), palette.map(i => source.boneInverses[i]));
    if (this.mount) this.charm = new CharmSwing(skeleton, this.mount);
    this.mesh.bind(skeleton, base.bindMatrix);
    this.mesh.name = 'Equipped' + part;
    this.original = original;
    original.visible = false;
    root.add(this.mesh);
    return true;
  }

  detach() {
    if (!this.original) return;
    this.original.visible = true;
    this.original = undefined;
    this.charm?.bone.removeFromParent();
    this.charm = undefined;
    this.mesh.removeFromParent();
    this.mesh.skeleton.dispose();
    this.mesh.skeleton.bones = [];
    this.mesh.skeleton.boneInverses = [];
  }

  dispose() {
    this.detach();
    // A superseded request may never have been mounted.
    this.mesh.skeleton ??= new Skeleton();
    disposeTree(this.mesh);
  }
}
