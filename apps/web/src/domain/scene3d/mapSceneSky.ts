/**
 * The sky behind the map: the 2D sky cube, a box drawn on the far plane, and
 * the 3D skybox, drawn with its own camera before the map covers it. Also the
 * cubes that fog and water reflections read.
 */
import {
  BackSide, BoxGeometry, CompressedCubeTexture, LinearFilter, LinearMipmapLinearFilter, Mesh, NoColorSpace, Scene, ShaderMaterial,
  SRGBColorSpace, Vector3, type Object3D, type PerspectiveCamera, type Texture,
} from 'three';

import type { MapBackdrop, MapCube, MapSky } from '../../data/vmsc/sky';
import type { Uniforms } from './mapSceneMaterials';
import { COMPRESSED_FORMATS } from './mapSceneTextures';
import { sourcePoint } from './sceneMath';

/**
 * Where a world direction (Y up) reads a cube stored with Source's Z up, turned by `yaw` (cos, sin) about Z: world to
 * the cube's own frame, as VRF's sky and cubemap fog transforms are.
 */
export const SKY_LOOKUP = `
vec3 sourceVector(vec3 v) {
  return vec3(v.x, -v.z, v.y);
}
vec3 skyLookup(vec3 direction, vec2 yaw) {
  vec3 v = sourceVector(direction);
  return vec3(yaw.x * v.x + yaw.y * v.y, -yaw.y * v.x + yaw.x * v.y, v.z);
}
`;

/** Needs SKY_LOOKUP. `direction` is in world space. */
export const SKY_CUBE = `
uniform samplerCube skyCube;
uniform vec3 skyIntensity;
uniform vec2 skyYaw;
vec3 sampleSky(vec3 direction) {
  return textureCube(skyCube, skyLookup(direction, skyYaw)).rgb * skyIntensity;
}
`;

const BACKDROP_VERTEX = `
varying vec3 vDirection;
void main() {
  vDirection = position;
  // Rotation only, and on the far plane whatever the camera's range.
  gl_Position = (projectionMatrix * vec4(mat3(viewMatrix) * position, 1.0)).xyww;
}
`;

const BACKDROP_FRAGMENT = `${SKY_LOOKUP}${SKY_CUBE}
varying vec3 vDirection;
void main() {
  gl_FragColor = vec4(sampleSky(normalize(vDirection)), 1.0);
}
`;

/**
 * The level of `cube`'s texture with 8 texels a face, the blurriest that fog and water read, and how many levels
 * above the first shipped one are left out.
 */
export const cubeLevels = ({ sourceSize, size }: MapCube): [number, number] =>
  [Math.log2(sourceSize) - 3, Math.log2(sourceSize / size)];

/** Linear HDR faces or sRGB ones, listed +X -X +Y -Y +Z -Z within each level, in GL's order and orientation. */
export function createCubeTexture({ encoding, size, mips }: MapCube): Texture {
  const faces = Array.from({ length: 6 }, (_, face) => ({
    width: size,
    height: size,
    mipmaps: mips.map((level, index) => {
      const edge = size >> index;
      const bytes = level.length / 6;
      return { width: edge, height: edge, data: level.subarray(face * bytes, (face + 1) * bytes) };
    }),
  }));
  const texture = new CompressedCubeTexture(faces, COMPRESSED_FORMATS[encoding]);
  texture.colorSpace = encoding === 'bc6h' ? NoColorSpace : SRGBColorSpace;
  texture.magFilter = LinearFilter;
  texture.minFilter = mips.length > 1 ? LinearMipmapLinearFilter : LinearFilter;
  texture.generateMipmaps = false;
  texture.needsUpdate = true;
  return texture;
}

export function skyUniforms(backdrop: MapBackdrop | null, cube: Texture | null): Uniforms {
  if (backdrop === null) return {};
  const yaw = backdrop.yaw * Math.PI / 180;
  return {
    skyCube: { value: cube },
    skyIntensity: { value: backdrop.intensity },
    skyYaw: { value: [Math.cos(yaw), Math.sin(yaw)] },
  };
}

/** What is drawn before the map, then covered by it: the sky cube and the 3D skybox. */
export interface MapSceneBackground {
  readonly scene: Scene;
  /** Turns `sky` the way `camera` looks, from where the camera is in the skybox. */
  aim(camera: PerspectiveCamera, sky: PerspectiveCamera): void;
}

interface BackgroundSource {
  readonly backdrop: MapBackdrop | null;
  readonly sky: MapSky | null;
  /** The map's shared uniforms, which hold the sky cube's. */
  readonly uniforms: Uniforms;
  readonly own: <T extends { dispose(): void }>(value: T) => T;
  /** The 3D skybox's surfaces, drawn over the sky cube. */
  readonly skybox: (sky: MapSky) => Object3D;
}

export function createBackground({ backdrop, sky, uniforms, own, skybox }: BackgroundSource): MapSceneBackground | null {
  if (backdrop === null && sky === null) return null;
  const scene = new Scene();
  if (backdrop !== null) {
    const geometry = own(new BoxGeometry(2, 2, 2));
    const material = own(new ShaderMaterial({
      uniforms, vertexShader: BACKDROP_VERTEX, fragmentShader: BACKDROP_FRAGMENT,
      side: BackSide, depthTest: false, depthWrite: false,
    }));
    const mesh = new Mesh(geometry, material);
    // Around whatever position the camera has, and behind the 3D skybox.
    mesh.frustumCulled = false;
    mesh.renderOrder = -Number.MAX_SAFE_INTEGER;
    scene.add(mesh);
  }
  if (sky !== null) scene.add(skybox(sky));
  const reference = sky === null ? null : new Vector3(...sourcePoint(sky.reference));
  const origin = sky === null ? null : new Vector3(...sourcePoint(sky.camera.origin));
  return {
    scene,
    aim: (camera, target) => {
      target.quaternion.copy(camera.quaternion);
      target.fov = camera.fov;
      target.aspect = camera.aspect;
      // The skybox is never scaled; its camera moves less than the map's.
      if (sky === null) target.position.set(0, 0, 0);
      else target.position.copy(camera.position).sub(reference!).divideScalar(sky.camera.scale).add(origin!);
      target.updateProjectionMatrix();
    },
  };
}
