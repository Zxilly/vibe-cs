/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import {
  BackSide, Box3, BoxGeometry, BufferAttribute, BufferGeometry, Group, Mesh, MeshBasicMaterial, PerspectiveCamera, Scene, ShaderMaterial, Sphere,
  Vector3, Vector4,
  type Material, type Plane, type Texture,
} from 'three';

import type { MapBatch, MapBatchSection, MapScene } from '../../data/mapSceneBinary';
import { tonemapCurve } from './mapSceneMath';
import { createSurfaceMaterial, isBlended, type SurfacePass, type Uniforms } from './mapSceneMaterials';
import { BACKDROP_FRAGMENT, BACKDROP_VERTEX } from './mapSceneShaders';
import { createCubeTexture, createTexture, CUBE_EXTENSION, textureExtension } from './mapSceneTextures';
import { mapVisibility } from './mapSceneVisibility';
import { sourcePoint } from './sceneMath';
import type { SmokeSunShadowUniforms } from './smokeSunShadows';

export interface MapSceneObjects {
  readonly root: Group;
  /** World space (Y up). The 3D skybox is not part of it. */
  readonly bounds: Box3;
  /** What is drawn before the map, then covered by it: the sky cube and the 3D skybox. */
  readonly background: {
    readonly scene: Scene;
    /** Turns `sky` the way `camera` looks, from where the camera is in the skybox. */
    aim(camera: PerspectiveCamera, sky: PerspectiveCamera): void;
  } | null;
  /** The WebGL extensions the textures in use need. */
  readonly extensions: ReadonlySet<string>;
  /** Moves animated surfaces to a time of the owner's clock. */
  setTime(seconds: number): void;
  /** Whether elapsed replay time can change the map depth. */
  readonly depthIsStatic: boolean;
  /** Cull the same static ranges for the depth and colour passes. */
  setView(camera: PerspectiveCamera): void;
  /** Render the same map geometry and cutout silhouettes for smoke occlusion. */
  setDepthPass(active: boolean): void;
  dispose(): void;
}

// Share bounds calculations for immutable decoded positions. Each geometry owns its mutable box.
const boundsByPositions = new WeakMap<Uint16Array, Box3>();

/** Batch positions are packed three per vertex, without morphs or normalization. */
function batchBounds(positions: Uint16Array): Box3 {
  const cached = boundsByPositions.get(positions);
  if (cached !== undefined) return cached.clone();

  let minX = Infinity, minY = Infinity, minZ = Infinity;
  let maxX = -Infinity, maxY = -Infinity, maxZ = -Infinity;
  for (let i = 0; i < positions.length; i += 3) {
    const x = positions[i]!, y = positions[i + 1]!, z = positions[i + 2]!;
    minX = Math.min(minX, x);
    minY = Math.min(minY, y);
    minZ = Math.min(minZ, z);
    maxX = Math.max(maxX, x);
    maxY = Math.max(maxY, y);
    maxZ = Math.max(maxZ, z);
  }
  const bounds = new Box3(new Vector3(minX, minY, minZ), new Vector3(maxX, maxY, maxZ));
  boundsByPositions.set(positions, bounds);
  return bounds.clone();
}

export function createMapSceneObjects(
  map: MapScene, clipping: Plane[], smokeShadows?: SmokeSunShadowUniforms,
): MapSceneObjects {
  const disposables: { dispose(): void }[] = [];
  const own = <T extends { dispose(): void }>(value: T): T => { disposables.push(value); return value; };

  const textures = new Map<string, Texture>();
  const extensions = new Set<string>();
  const texture = (index: number, srgb: boolean, wrap: 'repeat' | 'clamp' = 'repeat'): Texture => {
    const key = `${index}:${srgb}:${wrap}`;
    let existing = textures.get(key);
    if (existing === undefined) {
      const needed = textureExtension(map.textures[index]!.encoding, srgb);
      if (needed !== null) extensions.add(needed);
      existing = own(createTexture(map.textures[index]!, srgb, wrap));
      textures.set(key, existing);
    }
    return existing;
  };
  // Stand-ins keep plain materials on one shader: white colour, full mask.
  const white = own(createTexture({ encoding: 'rgba8', mips: [{ width: 1, height: 1, data: new Uint8Array([255, 255, 255, 255]) }] }, true));
  const fullMask = own(createTexture({ encoding: 'r8', mips: [{ width: 1, height: 1, data: new Uint8Array([255]) }] }, false));
  // A missing attribute reads as black. These serve every batch without the
  // stream: white tint and vertex colour, no paint, a second set at zero.
  const whiteVertices = new BufferAttribute(new Uint8Array(65_535 * 4).fill(255), 4, true);
  const unpainted = new BufferAttribute(Uint8Array.from({ length: 65_535 * 4 }, (_, index) => index % 4 === 3 ? 255 : 0), 4, true);
  const zeroUvs = new BufferAttribute(new Uint16Array(65_535 * 2), 2);

  const { lighting, backdrop, sky } = map;
  const curve = tonemapCurve(lighting.tonemap);
  const cube = backdrop === null ? null : own(createCubeTexture(backdrop));
  if (cube !== null) extensions.add(CUBE_EXTENSION);
  const yaw = (backdrop?.yaw ?? 0) * Math.PI / 180;
  // Tonemap, lightmaps and sky cube: one set of uniform objects for everything drawn.
  const depthPass = { value: false };
  const common: Uniforms = {
    mapDepthOnly: depthPass,
    toneCurve: { value: new Vector4(curve.p, curve.q, curve.r, curve.s) },
    toneRange: { value: new Vector4(curve.u, curve.scale, curve.white, curve.gain) },
    ...(lighting.lightmap === null ? {} : {
      irradianceMap: { value: texture(lighting.lightmap.irradiance, false, 'clamp') },
      shadowMap: { value: texture(lighting.lightmap.shadow, false, 'clamp') },
      shadowMask: { value: new Vector4(...lighting.lightmap.shadowMask) },
      lightmapScale: { value: lighting.lightmap.uvScale },
    }),
    ...(backdrop === null ? {} : {
      skyCube: { value: cube },
      skyIntensity: { value: backdrop.intensity },
      skyYaw: { value: [Math.cos(yaw), Math.sin(yaw)] },
    }),
  };
  const sun = (direction: readonly [number, number, number], color: readonly [number, number, number]): Uniforms => ({
    sunDirection: { value: new Vector3(...sourcePoint(direction)) },
    sunColor: { value: color },
  });

  /** Meshes of one batch list under its own position grid, Source Z up -> Three Y up. */
  const timed: ((seconds: number) => void)[] = [];
  const colourOnly: Material[] = [];
  const depthMaterials = new Map<Material['side'], { surface: MeshBasicMaterial; group: MeshBasicMaterial[] }>();
  const opaqueDepth: { mesh: Mesh; colour: Material | Material[]; depth: Material | Material[] }[] = [];
  const depthMaterial = ({ side, clippingPlanes }: MeshBasicMaterial) => {
    let depth = depthMaterials.get(side);
    if (depth === undefined) {
      const surface = own(new MeshBasicMaterial({ side, clippingPlanes, colorWrite: false }));
      depth = { surface, group: [surface] };
      depthMaterials.set(side, depth);
    }
    return depth;
  };
  const surfaces = (batches: readonly MapBatch[], pass: SurfacePass) => {
    const root = new Group();
    root.rotation.x = -Math.PI / 2;
    const grid = new Group();
    grid.position.fromArray(pass.grid.origin as number[]);
    grid.scale.fromArray(pass.grid.step as number[]);
    // The position grid and batch meshes have fixed local transforms.
    grid.updateMatrix();
    grid.matrixAutoUpdate = false;
    root.add(grid);
    const gridDiagonal = Math.hypot(...pass.grid.step);
    const cullable: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
    let depthIsStatic = true;
    const meshes = batches.map((batch) => {
      const data = map.materials[batch.material]!;
      const geometry = own(new BufferGeometry());
      geometry.setAttribute('position', new BufferAttribute(batch.positions, 3));
      geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
      geometry.setAttribute('tint', batch.tints === null ? whiteVertices : new BufferAttribute(batch.tints, 4, true));
      if (batch.lightmapUvs !== null) geometry.setAttribute('mapLightmapUv', new BufferAttribute(batch.lightmapUvs, 2, true));
      if (batch.light !== null) geometry.setAttribute('mapLight', new BufferAttribute(batch.light, 4, true));
      const kind = data.water !== null ? 'water' : data.blend?.kind;
      if (kind === 'water' || kind === 'height' || kind === 'mask') {
        geometry.setAttribute('mapPaint', batch.paint === null ? unpainted : new BufferAttribute(batch.paint, 4, true));
      }
      if (kind === 'height' || kind === 'decal') {
        geometry.setAttribute('mapUv2', batch.uvs2 === null ? zeroUvs : new BufferAttribute(batch.uvs2.data, 2));
      }
      if (kind === 'height') geometry.setAttribute('mapColor', batch.colors === null ? whiteVertices : new BufferAttribute(batch.colors, 4, true));
      geometry.setIndex(new BufferAttribute(batch.indices, 1));
      geometry.boundingBox = batchBounds(batch.positions);
      geometry.boundingSphere = geometry.boundingBox!.getBoundingSphere(new Sphere());
      const surface = createSurfaceMaterial(batch, pass, gridDiagonal);
      own(surface.material);
      if (!pass.sky && !surface.material.depthWrite) colourOnly.push(surface.material);
      if (surface.setTime !== null) {
        timed.push(surface.setTime);
        if (surface.material.depthWrite && surface.material.alphaTest > 0) depthIsStatic = false;
      }
      if (batch.sections.length > 0) geometry.addGroup(0, batch.indices.length, 0);
      const mesh = new Mesh(geometry, batch.sections.length > 0 ? [surface.material] : surface.material);
      if (!pass.sky && !batch.overlay && data.alpha === 'opaque' && data.water === null) {
        // These surfaces write depth using only their positions and the cutaway plane.
        const depth = depthMaterial(surface.material);
        const colour = mesh.material;
        opaqueDepth.push({ mesh, colour, depth: Array.isArray(colour) ? depth.group : depth.surface });
      }
      if (!batch.overlay && !isBlended(data) && data.water === null) {
        // Three's transformed sphere grows by the largest scale axis, even
        // when the geometry is narrow on that axis. Test the actual box.
        mesh.frustumCulled = false;
        cullable.push({ mesh, sections: batch.sections });
      }
      // Over the overlays (a pool floor's caustics), under smoke and fire,
      // whatever the distance sort of map-sized sheets would say.
      if (kind === 'water') mesh.renderOrder = -0.5;
      mesh.matrixAutoUpdate = false;
      grid.add(mesh);
      return mesh;
    });

    // Overlays layer beneath other blended surfaces and effects: a higher order on
    // top, within one order the blended ones on the depth-writing ones, and
    // otherwise as listed (the sort is stable).
    const overlays = batches
      .map(({ overlay, order, material }, index) => ({ overlay, order, index, blended: isBlended(map.materials[material]!) }))
      .filter((batch) => batch.overlay)
      .sort((a, b) => a.order - b.order || Number(a.blended) - Number(b.blended));
    overlays.forEach(({ index }, rank) => { meshes[index]!.renderOrder = rank - overlays.length; });
    root.updateMatrixWorld(true);
    return { root, meshes, depthIsStatic, setView: mapVisibility(cullable, pass.clipping) };
  };

  const shared = { textures: map.textures, materials: map.materials, texture, white, fullMask, reflective: cube !== null };
  const main = surfaces(map.batches, {
    ...shared, uniforms: { ...common, ...sun(lighting.sunDirection, lighting.sunColor), ...smokeShadows }, clipping,
    grid: { origin: map.origin, step: map.step }, worldScale: 1, sky: false,
  });
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of main.meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  let background: MapSceneObjects['background'] = null;
  if (backdrop !== null || sky !== null) {
    const scene = new Scene();
    if (backdrop !== null) {
      const geometry = own(new BoxGeometry(2, 2, 2));
      const material = own(new ShaderMaterial({
        uniforms: common, vertexShader: BACKDROP_VERTEX, fragmentShader: BACKDROP_FRAGMENT,
        side: BackSide, depthTest: false, depthWrite: false,
      }));
      const mesh = new Mesh(geometry, material);
      // Around whatever position the camera has, and behind the 3D skybox.
      mesh.frustumCulled = false;
      mesh.renderOrder = -Number.MAX_SAFE_INTEGER;
      scene.add(mesh);
    }
    // A backdrop: the cutaway does not cut it.
    const skyObjects = sky === null ? null : surfaces(sky.batches, {
      ...shared, uniforms: { ...common, ...sun(sky.sunDirection, sky.sunColor) }, clipping: null,
      grid: { origin: sky.origin, step: sky.step }, worldScale: sky.camera.scale, sky: true,
    });
    if (skyObjects !== null) scene.add(skyObjects.root);
    const reference = sky === null ? null : new Vector3(...sourcePoint(sky.reference));
    const origin = sky === null ? null : new Vector3(...sourcePoint(sky.camera.origin));
    background = {
      scene,
      aim: (camera, target) => {
        target.quaternion.copy(camera.quaternion);
        target.fov = camera.fov;
        target.aspect = camera.aspect;
        // The skybox is never scaled; its camera moves less than the map's.
        if (sky === null) target.position.set(0, 0, 0);
        else target.position.copy(camera.position).sub(reference!).divideScalar(sky.camera.scale).add(origin!);
        target.updateProjectionMatrix();
        skyObjects?.setView(target);
      },
    };
  }

  return {
    root: main.root,
    bounds,
    background,
    extensions,
    depthIsStatic: main.depthIsStatic,
    setTime: (seconds) => { for (const move of timed) move(seconds); },
    setView: main.setView,
    setDepthPass: (active) => {
      depthPass.value = active;
      for (const material of colourOnly) material.visible = !active;
      for (const { mesh, colour, depth } of opaqueDepth) mesh.material = active ? depth : colour;
    },
    dispose: () => {
      main.root.removeFromParent();
      background?.scene.clear();
      for (const value of disposables) value.dispose();
    },
  };
}
