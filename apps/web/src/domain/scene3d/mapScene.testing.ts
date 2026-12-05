/**
 * Shared fixtures of the map scene tests: the golden artifact of the Rust
 * encoder, a small scene built in memory, and a surface's shader as Three
 * patches it. Imported by tests only.
 */
import { readFileSync } from 'node:fs';

import { Mesh, ShaderLib, type Material, type Object3D, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';

import { decodeMapScene, type MapScene } from '../../data/mapSceneBinary';
import type { MapAlphaMode, MapFogMode } from '../../data/vmsc/materials';

/** The golden artifact written by the Rust encoder, decoded. */
export const goldenMapScene = (): MapScene => decodeMapScene(Uint8Array.from(
  readFileSync(new URL('../../../../../crates/source-assets/tests/fixtures/map_scene.vmsc', import.meta.url)),
).buffer);

/** Surfaces only: the sky cube's box has no tint. */
export function surfaceMeshes(root: Object3D): Mesh[] {
  const meshes: Mesh[] = [];
  root.traverse((object) => {
    if (object instanceof Mesh && object.geometry.getAttribute('tint') !== undefined) meshes.push(object);
  });
  return meshes;
}

/** The material's shader and uniforms, patched as Three would patch them. */
export function compileMaterial(material: Material) {
  const shader = { uniforms: {}, vertexShader: ShaderLib.basic.vertexShader, fragmentShader: ShaderLib.basic.fragmentShader } as WebGLProgramParametersWithUniforms;
  material.onBeforeCompile(shader, null as unknown as WebGLRenderer);
  return shader;
}

export const level = (width: number, bytes: number) => ({ width, height: width, data: new Uint8Array(bytes) });

export const surface = (alpha: MapAlphaMode, extra = {}) => ({
  texture: 0,
  tintMask: null,
  tintMaskLayers: false,
  alpha,
  alphaCutoff: alpha === 'cutout' ? 0.5 : 0,
  fog: 'tint' as MapFogMode,
  opacity: 0.5,
  twoSided: false,
  keepBackNormals: false,
  transmissive: null,
  uv: [2, 0, 0.25, 0, 4, 0.5] as const,
  projected: false,
  unlit: false,
  scroll: [0, 0] as const,
  animation: null,
  selfIllum: null,
  colorAdjust: null,
  colorAdjustClamped: false,
  colorBoost: 1,
  depthWrite: alpha === 'opaque' || alpha === 'cutout',
  depthTest: true,
  blend: null,
  water: null,
  ...extra,
});

export const batch = (index: number, overlay = false, tints: Uint8Array | null = null, light: Uint8Array | null = new Uint8Array(12)) => ({
  material: index,
  overlay,
  order: overlay ? index : 0,
  uvOrigin: [1, 2] as const,
  uvStep: [0.1, 0.2] as const,
  positions: new Uint16Array([0, 0, 0, 0, 100, 0, 0, 0, 0, 200, 10, 0]),
  uvs: new Uint16Array(6),
  uvs2: null,
  tints,
  paint: null,
  colors: null,
  lightmapUvs: null,
  light,
  shadows: null,
  backLight: null,
  indices: new Uint16Array([0, 1, 2]),
});

/** One triangle per alpha mode: the additive and modulating ones unlit, as their shaders are, the rest lit by vertex. */
export function mapScene(): MapScene {
  return {
    origin: [-50, -100, -10],
    step: [2, 2, 0.5],
    textures: [
      { encoding: 'bc1', mips: [level(16, 128), level(8, 32), level(4, 8)] },
      { encoding: 'r8', mips: [level(2, 4)] },
    ],
    materials: [surface('opaque', { tintMask: 1 }), surface('cutout', { twoSided: true }), surface('blend'),
      surface('additive', { fog: 'fade', unlit: true }), surface('multiply', { unlit: true }),
      surface('mod2x', { texture: 0, fog: 'mod2x', unlit: true })],
    batches: [batch(0, false, new Uint8Array(12)), batch(1), batch(2, true), batch(3, true, null, null), batch(4, false, null, null),
      batch(5, false, null, null)],
    lighting: {
      sunDirection: [0, 0.6, 0.8],
      sunColor: [3, 2, 1],
      lightmap: null,
      lights: [],
    },
    post: {
      tonemap: { scale: 2, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1, toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
      exposure: null,
      bloom: null,
      vignette: null,
      colorCorrection: null,
    },
    sky: null,
    cubes: [],
    backdrop: null,
    fog: { gradient: null, cubemap: null },
  };
}
