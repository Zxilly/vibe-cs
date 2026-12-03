/**
 * The Three objects of one map scene, owned by one renderer. Several renderers
 * can be alive over the same decoded scene: they share its typed arrays, never
 * a BufferGeometry or Texture, because disposing one frees it everywhere.
 */
import {
  BackSide, Box3, BoxGeometry, BufferAttribute, BufferGeometry, Data3DTexture, DataTexture, FloatType, Frustum, Group, HalfFloatType,
  LinearFilter, Matrix4, Mesh, RepeatWrapping, RGFormat,
  MeshBasicMaterial, PerspectiveCamera, RGBAFormat, Scene, ShaderMaterial, Sphere, Vector2, Vector3, Vector4,
  type Camera, type Material, type Plane, type Texture,
} from 'three';

import type { MapAtmosphere, MapBatch, MapBatchSection, MapFogLayer, MapLocalIbl, MapReflectionProbe, MapScene } from '../../data/mapSceneBinary';
import { mapBatchBounds } from './mapBatchBounds';
import { tonemapCurve } from './mapSceneMath';
import { createSurfaceMaterial, isBlended, type SurfacePass, type Uniforms, type WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { BACKDROP_FRAGMENT, BACKDROP_VERTEX } from './mapSceneShaders';
import { createCubeTexture, createReflectionTexture, createTexture, CUBE_EXTENSION, textureExtension } from './mapSceneTextures';
import { mapVisibility } from './mapSceneVisibility';
import { sourcePoint } from './sceneMath';
import { createBakedLocalLightUniforms } from './mapLocalLights';
import { MapAmbientEffectsRenderer, sampleMapWind, type MapAmbientBundle } from './mapAmbientEffects';
import { SkyEffectsRenderer } from './skyEffects';
import type { SmokeSunShadowUniforms } from './smokeSunShadows';
import type { DynamicPointLightUniforms } from './combatEffects';
import type { PlayerSunShadowPass } from './playerSunShadows';

export interface MapSceneObjects {
  readonly root: Group;
  /** World space (Y up). The 3D skybox is not part of it. */
  readonly bounds: Box3;
  /** What is drawn before the map, then covered by it: the sky cube and the 3D skybox. */
  readonly background: {
    readonly scene: Scene;
    readonly effects: SkyEffectsRenderer | null;
    readonly feathered: Scene | null;
    /** Turns `sky` the way `camera` looks, from where the camera is in the skybox. */
    aim(camera: PerspectiveCamera, sky: PerspectiveCamera): void;
  } | null;
  /** The WebGL extensions the textures in use need. */
  readonly extensions: ReadonlySet<string>;
  /** Shared GPU resources, valid for the lifetime of these map objects. */
  readonly localIbl: Uniforms;
  readonly fog: Uniforms;
  readonly environmentBrdf: Texture | null;
  /** Resolved opaque HDR color and standard perspective depth, in framebuffer pixels. */
  readonly waterOpaqueScene: WaterOpaqueSceneUniforms;
  readonly hasWater: boolean;
  readonly sunCasters: { readonly root: Group; setView(camera: Camera): void };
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

/** Bind with MAP_LOCAL_IBL_GLSL. The function takes Three world space. */
export function mapLocalIblUniforms(map?: MapSceneObjects | null): Uniforms {
  return map?.localIbl ?? { ...skyUniforms(null, null), ...reflectionUniforms() };
}

/** Bind with MAP_FOG_GLSL. The function takes Three world space. */
export function mapFogUniforms(map?: MapSceneObjects | null): Uniforms {
  return map?.fog ?? { ...skyUniforms(null, null), ...fogUniforms() };
}

function skyUniforms(backdrop: MapScene['backdrop'], cube: Texture | null): Uniforms {
  const yaw = (backdrop?.yaw ?? 0) * Math.PI / 180;
  return {
    skyCube: { value: cube },
    skyIntensity: { value: backdrop?.intensity ?? [0, 0, 0] },
    skyYaw: { value: [Math.cos(yaw), Math.sin(yaw)] },
    mapSkyMaxLod: { value: (backdrop?.mips.length ?? 1) - 1 },
    mapHasSky: { value: cube !== null },
  };
}

/** One nearest-filtered table for cell heads, candidate lists and probe records. */
function reflectionLookup(ibl: MapLocalIbl) {
  const boundsOf = ({ origin, rows }: MapReflectionProbe, mins: readonly number[], maxs: readonly number[]) => {
    const extent = (bound: typeof Math.min) => new Vector3(...[0, 1, 2].map((axis) => origin[axis]!
      + rows.reduce((sum, row, i) => sum + bound(row[axis]! * mins[i]!, row[axis]! * maxs[i]!), 0)) as [number, number, number]);
    return new Box3(extent(Math.min), extent(Math.max));
  };
  const boxes = ibl.probes.map((probe) => boundsOf(probe, probe.mins, probe.maxs));
  const bounds = new Box3();
  for (const box of boxes) bounds.union(box);
  const origin = bounds.min;
  const extent = bounds.getSize(new Vector3());
  let cellSize = Math.max(128, Math.max(extent.x, extent.y, extent.z) / 128);
  const dimensions = new Vector3();
  const resize = () => dimensions.copy(extent).divideScalar(cellSize).ceil().max(new Vector3(1, 1, 1));
  resize();
  while (dimensions.x * dimensions.y * dimensions.z > 65_536) {
    cellSize *= 2;
    resize();
  }
  const cells = Array.from({ length: dimensions.x * dimensions.y * dimensions.z }, (): number[] => []);
  const high = dimensions.clone().subScalar(1);
  const cell = (position: Vector3) => position.clone().sub(origin).divideScalar(cellSize).floor().min(high);
  boxes.forEach((box, probe) => {
    const min = cell(box.min), max = cell(box.max);
    for (let z = min.z; z <= max.z; z += 1) for (let y = min.y; y <= max.y; y += 1) for (let x = min.x; x <= max.x; x += 1) {
      cells[x + dimensions.x * (y + dimensions.y * z)]!.push(probe);
    }
  });
  const index = new Map<string, number>();
  const lists: number[] = [];
  const headers = new Float32Array(4 * cells.length);
  cells.forEach((probes, i) => {
    const key = probes.join(',');
    let offset = index.get(key);
    if (offset === undefined) {
      offset = cells.length + lists.length / 4;
      index.set(key, offset);
      for (let at = 2; at < probes.length; at += 4) {
        lists.push(probes[at]!, probes[at + 1] ?? 0, probes[at + 2] ?? 0, probes[at + 3] ?? 0);
      }
    }
    headers.set([probes.length, offset, probes[0] ?? 0, probes[1] ?? 0], i * 4);
  });
  const firstProbe = cells.length + lists.length / 4;
  const width = 1024;
  const height = Math.ceil((firstProbe + 7 * ibl.probes.length) / width);
  const data = new Float32Array(width * height * 4);
  data.set(headers);
  data.set(lists, headers.length);
  ibl.probes.forEach((probe, i) => {
    const { rows, origin, slice, mins, maxs, projectionMins, projectionMaxs, edgeFade } = probe;
    const inverseFade = edgeFade.map((distance) => 1 / Math.max(distance, 0.01));
    const at = (firstProbe + 7 * i) * 4;
    const axes = [0, 1, 2].map((axis) => rows.findIndex((row) => Math.abs(row[axis]!) > 0.999_999
      && row.every((value, i) => i === axis || Math.abs(value) < 1e-5)));
    if (axes.every((axis) => axis >= 0)) {
      // A signed permutation needs neither rotation nor three plane-offset reads in the shader.
      const box = boxes[i]!;
      const sameProjection = mins.every((min, axis) => min === projectionMins[axis] && maxs[axis] === projectionMaxs[axis]);
      const projected = sameProjection ? box : boundsOf(probe, projectionMins, projectionMaxs);
      data.set([...origin, Number(sameProjection), ...axes.map((axis) => inverseFade[axis]!), 0], at);
      data.set([...box.min.toArray(), -slice - 1, ...box.max.toArray(), 0,
        ...projected.min.toArray(), 0, ...projected.max.toArray(), 0], at + 12);
    } else {
      const angle = rows.flatMap((row) => [...row, -row.reduce((sum, value, axis) => sum + value * origin[axis]!, 0)]);
      data.set([...angle, ...mins, slice, ...maxs, inverseFade[0]!, ...projectionMins, inverseFade[1]!, ...projectionMaxs, inverseFade[2]!], at);
    }
  });
  const texture = new DataTexture(data, width, height, RGBAFormat, FloatType);
  texture.needsUpdate = true;
  return { texture, origin, dimensions, cellSize, firstProbe };
}

function reflectionUniforms(ibl: MapLocalIbl | null = null, own?: (texture: Texture) => Texture): Uniforms {
  const grid = ibl === null || ibl.probes.length === 0 ? null : reflectionLookup(ibl);
  return {
    mapHasLocalIbl: { value: grid !== null },
    mapIblAtlas: { value: ibl === null ? null : own!(createReflectionTexture(ibl)) },
    mapIblLookup: { value: grid === null ? null : own!(grid.texture) },
    mapIblGrid: { value: grid?.dimensions ?? new Vector3() },
    mapIblOrigin: { value: grid?.origin ?? new Vector3() },
    mapIblCell: { value: grid?.cellSize ?? 1 },
    mapIblFirstProbe: { value: grid?.firstProbe ?? 0 },
    mapIblColumns: { value: ibl?.columns ?? 1 },
  };
}

function fogUniforms(fog?: MapAtmosphere): Uniforms {
  const gradient = fog?.gradient, cube = fog?.cubemap;
  const range = (layer: MapFogLayer | null | undefined) => {
    if (!layer?.enabled) return new Vector4(0, 0, 0, 0);
    const scale = 1 / Math.max(layer.end - layer.start, 0.01);
    return new Vector4(-layer.start * scale, scale, layer.maxOpacity, layer.exponent);
  };
  const height = (layer: MapFogLayer | null | undefined) => {
    if (!layer?.height) return [0, 0, 0];
    const [start, end, exponent] = layer.height;
    const scale = 1 / (end - start);
    return [end * scale, -scale, exponent];
  };
  return {
    mapGradientFog: { value: range(gradient) },
    mapGradientFogHeight: { value: height(gradient) },
    mapGradientFogColor: { value: gradient?.color ?? [0, 0, 0] },
    mapCubemapFog: { value: range(cube) },
    mapCubemapFogHeight: { value: height(cube) },
    mapCubemapFogLod: { value: cube?.lod ?? 0 },
    mapHorizonFogDistance: { value: Math.max(gradient?.enabled ? gradient.end : 0, cube?.enabled ? cube.end : 0) },
    mapFogWorldOrigin: { value: new Vector3() },
    mapFogWorldScale: { value: 1 },
    mapSkyAtmosphereEye: { value: new Vector3() },
  };
}

export function createMapSceneObjects(
  map: MapScene, clipping: Plane[], smokeShadows?: SmokeSunShadowUniforms, mapOutputLinear = { value: false },
  playerShadows?: PlayerSunShadowPass['uniforms'], pointLights?: DynamicPointLightUniforms,
): MapSceneObjects {
  const disposables: { dispose(): void }[] = [];
  const own = <T extends { dispose(): void }>(value: T): T => { disposables.push(value); return value; };

  const textures = new Map<string, Texture>();
  const extensions = new Set<string>();
  const texture = (index: number, srgb: boolean, wrap: 'repeat' | 'clamp' = 'repeat'): Texture => {
    srgb = srgb && map.textures[index]!.encoding !== 'r8';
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
  const localLights = map.bakedLocalLights?.length ? own(createBakedLocalLightUniforms(map.bakedLocalLights)) : null;
  const lightFrustum = new Frustum();
  const viewProjection = new Matrix4();
  const mapTime = { value: 0 };
  const foliageVolumes = map.foliageVolumes?.map(({ dimensions, data }) => {
    const volume = own(new Data3DTexture(data as Uint8Array<ArrayBuffer>, ...dimensions));
    volume.format = RGBAFormat;
    volume.wrapS = volume.wrapT = volume.wrapR = RepeatWrapping;
    volume.minFilter = volume.magFilter = LinearFilter;
    volume.needsUpdate = true;
    return volume;
  }) ?? [];
  const environment = (bundle: MapAmbientBundle | undefined, parent: Group | Scene) => {
    if (bundle === undefined) return;
    const effects = own(new MapAmbientEffectsRenderer(bundle));
    parent.add(effects.root);
    timed.push((seconds) => effects.update(seconds));
  };
  const wind = (ambient: MapAmbientBundle | undefined) => {
    const authored = ambient?.wind ?? null;
    const strength = { value: 0.5 };
    if (authored !== null) timed.push((seconds) => { strength.value = sampleMapWind(authored, seconds) / 100; });
    return { foliageWindDirection: { value: authored?.direction ?? [0, -1, 0] }, foliageWindStrength: strength };
  };
  // Source materials commonly share a 4×4 white AO asset. Check every shipped
  // mip once so these placeholders never need a sampler or secondary UV stream.
  const whiteOcclusion = new Set<number>();
  map.textures.forEach(({ encoding, mips }, index) => {
    if (encoding === 'r8' && mips[0]!.width <= 4 && mips[0]!.height <= 4
      && mips.every((mip) => mip.data.every((texel) => texel === 255))) whiteOcclusion.add(index);
  });
  const curve = tonemapCurve(lighting.tonemap);
  const cube = backdrop === null ? null : own(createCubeTexture(backdrop));
  if (cube !== null) extensions.add(CUBE_EXTENSION);
  const skyLight = skyUniforms(backdrop, cube);
  const brdf = map.environmentBrdf == null ? null : own(new DataTexture(map.environmentBrdf, 64, 64, RGFormat, HalfFloatType));
  if (brdf !== null) {
    brdf.magFilter = brdf.minFilter = LinearFilter;
    brdf.needsUpdate = true;
  }
  const localIbl = { ...skyLight, ...reflectionUniforms(lighting.localIbl ?? null, own) };
  const fog = { ...skyLight, ...fogUniforms(lighting.fog) };
  const hasFog = (lighting.fog?.gradient?.enabled && lighting.fog.gradient.maxOpacity > 0)
    || (cube !== null && lighting.fog?.cubemap?.enabled && lighting.fog.cubemap.maxOpacity > 0);
  // Tonemap, lightmaps and sky cube: one set of uniform objects for everything drawn.
  const depthPass = { value: false };
  const waterOpaqueScene: WaterOpaqueSceneUniforms = {
    tOpaqueColor: { value: null }, tOpaqueDepth: { value: null },
    uScreenSize: { value: new Vector2(1, 1) }, uCameraNearFar: { value: new Vector2(1, 2) },
    hasOpaqueScene: { value: false },
  };
  const common: Uniforms = {
    mapDepthOnly: depthPass,
    mapMaterialTime: mapTime,
    mapOutputLinear,
    toneCurve: { value: new Vector4(curve.p, curve.q, curve.r, curve.s) },
    toneRange: { value: new Vector4(curve.u, curve.scale, curve.white, curve.gain) },
    ...localIbl,
    ...fog,
    ...(brdf === null ? {} : { mapBrdf: { value: brdf } }),
    ...(lighting.lightmap === null ? {} : {
      irradianceMap: { value: texture(lighting.lightmap.irradiance, false, 'clamp') },
      shadowMap: { value: texture(lighting.lightmap.shadow, false, 'clamp') },
      shadowMask: { value: new Vector4(...lighting.lightmap.shadowMask) },
      lightmapScale: { value: lighting.lightmap.uvScale },
      ...(lighting.lightmap.directional == null ? {} : {
        directionalMap: { value: texture(lighting.lightmap.directional, false, 'clamp') },
      }),
    }),
  };
  const sun = (direction: readonly [number, number, number], color: readonly [number, number, number]): Uniforms => ({
    sunDirection: { value: new Vector3(...sourcePoint(direction)) },
    sunColor: { value: color },
  });

  /** Meshes of one batch list under its own position grid, Source Z up -> Three Y up. */
  const timed: ((seconds: number) => void)[] = [];
  const colourOnly: Material[] = [];
  const shadowRoot = new Group();
  const shadowSurfaces: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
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
    const grid = new Group();
    grid.rotation.x = -Math.PI / 2;
    grid.position.set(...sourcePoint(pass.grid.origin));
    grid.scale.set(...pass.grid.step);
    // The position grid and batch meshes have fixed local transforms.
    grid.updateMatrix();
    grid.matrixAutoUpdate = false;
    root.add(grid);
    const gridDiagonal = Math.hypot(...pass.grid.step);
    const cullable: { mesh: Mesh; sections: readonly MapBatchSection[] }[] = [];
    let depthIsStatic = true;
    const shadowUniforms: Uniforms = { ...pass.uniforms, mapDepthOnly: { value: true } };
    delete shadowUniforms['playerSunShadowEnabled'];
    delete shadowUniforms['playerSunShadowDepth'];
    const meshes = batches.map((batch) => {
      const data = map.materials[batch.material]!;
      const geometry = own(new BufferGeometry());
      geometry.setAttribute('position', new BufferAttribute(batch.positions, 3));
      geometry.setAttribute('uv', new BufferAttribute(batch.uvs, 2));
      geometry.setAttribute('tint', batch.tints === null ? whiteVertices : new BufferAttribute(batch.tints, 4, true));
      if (batch.lightmapUvs !== null) geometry.setAttribute('mapLightmapUv', new BufferAttribute(batch.lightmapUvs, 2, true));
      if (batch.light !== null) geometry.setAttribute('mapLight', new BufferAttribute(batch.light, 4, true));
      const kind = data.water !== null ? 'water' : data.blend?.kind;
      const surface = createSurfaceMaterial(batch, pass, gridDiagonal);
      if (kind === 'water' || kind === 'height' || kind === 'mask') {
        geometry.setAttribute('mapPaint', batch.paint === null ? unpainted : new BufferAttribute(batch.paint, 4, true));
      }
      if ('MAP_SECOND_UV' in surface.material.defines!) {
        geometry.setAttribute('mapUv2', batch.uvs2 === null ? zeroUvs : new BufferAttribute(batch.uvs2.data, 2));
      }
      const animatedFoliage = 'MAP_FOLIAGE_WIND' in surface.material.defines!;
      if (kind === 'height' || animatedFoliage) {
        geometry.setAttribute('mapColor', batch.colors === null ? (kind === 'height' ? whiteVertices : unpainted)
          : new BufferAttribute(batch.colors, 4, true));
      }
      if (animatedFoliage && surface.material.depthWrite) depthIsStatic = false;
      geometry.setIndex(new BufferAttribute(batch.indices, 1));
      geometry.boundingBox = mapBatchBounds(batch.positions).clone();
      geometry.boundingSphere = geometry.boundingBox!.getBoundingSphere(new Sphere());
      own(surface.material);
      if (!pass.sky && !surface.material.depthWrite) colourOnly.push(surface.material);
      if (surface.setTime !== null) {
        timed.push(surface.setTime);
        if (surface.material.depthWrite && surface.material.alphaTest > 0) depthIsStatic = false;
      }
      if (batch.sections.length > 0) geometry.addGroup(0, batch.indices.length, 0);
      const mesh = new Mesh(geometry, batch.sections.length > 0 ? [surface.material] : surface.material);
      if (!pass.sky && !batch.overlay && data.alpha === 'opaque' && data.water === null && !animatedFoliage) {
        // These surfaces write depth using only their positions and the cutaway plane.
        const depth = depthMaterial(surface.material);
        const colour = mesh.material;
        opaqueDepth.push({ mesh, colour, depth: Array.isArray(colour) ? depth.group : depth.surface });
      }
      if (!pass.sky && !batch.overlay && surface.material.depthWrite && data.water === null) {
        // Share the buffers but keep draw groups independent of the color frustum.
        const shadowGeometry = own(new BufferGeometry());
        for (const [name, attribute] of Object.entries(geometry.attributes)) shadowGeometry.setAttribute(name, attribute);
        shadowGeometry.setIndex(geometry.index);
        shadowGeometry.boundingBox = geometry.boundingBox;
        let material = depthMaterial(surface.material).surface;
        if (data.alpha === 'cutout') {
          // Retain authored alpha coverage without sampling the atlas being written.
          const caster = createSurfaceMaterial(batch, { ...pass, uniforms: shadowUniforms }, gridDiagonal);
          material = own(caster.material);
          material.colorWrite = false;
          if (caster.setTime !== null) timed.push(caster.setTime);
        }
        const shadow = new Mesh(shadowGeometry, batch.sections.length > 0 ? [material] : material);
        shadow.frustumCulled = false;
        shadow.matrixAutoUpdate = false;
        shadowRoot.add(shadow);
        shadowSurfaces.push({ mesh: shadow, sections: batch.sections });
      }
      if (!batch.overlay && !isBlended(data) && data.water === null) {
        // Three's transformed sphere grows by the largest scale axis, even
        // when the geometry is narrow on that axis. Test the actual box.
        mesh.frustumCulled = false;
        cullable.push({ mesh, sections: batch.sections });
      }
      // Over the overlays (a pool floor's caustics), under smoke and fire,
      // whatever the distance sort of map-sized sheets would say.
      if (kind === 'water' || data.response?.glass != null) mesh.renderOrder = -0.5;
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
    if (!pass.sky) {
      for (const { mesh } of shadowSurfaces) mesh.matrix.copy(grid.matrixWorld);
      shadowRoot.updateMatrixWorld(true);
    }
    return { root, meshes, depthIsStatic, setView: mapVisibility(cullable, pass.clipping) };
  };

  const shared = { textures: map.textures, materials: map.materials, texture, white, fullMask, whiteOcclusion, foliageVolumes,
    reflective: cube !== null || lighting.localIbl != null, fog: Boolean(hasFog) };
  const main = surfaces(map.batches, {
    ...shared, uniforms: { ...common, ...sun(lighting.sunDirection, lighting.sunColor), ...smokeShadows, ...playerShadows, ...pointLights,
      ...localLights?.uniforms, ...wind(map.ambient) }, clipping,
    grid: { origin: map.origin, step: map.step }, worldScale: 1, sky: false, waterOpaqueScene,
  });
  const bounds = new Box3();
  const box = new Box3();
  for (const mesh of main.meshes) bounds.union(box.copy(mesh.geometry.boundingBox!).applyMatrix4(mesh.matrixWorld));

  environment(map.ambient, main.root);

  let background: MapSceneObjects['background'] = null;
  if (backdrop !== null || sky !== null) {
    const scene = new Scene();
    if (backdrop !== null) {
      const geometry = own(new BoxGeometry(2, 2, 2));
      const material = own(new ShaderMaterial({
        uniforms: common, vertexShader: BACKDROP_VERTEX, fragmentShader: BACKDROP_FRAGMENT,
        defines: hasFog ? { MAP_FOG: '' } : {},
        side: BackSide, depthTest: false, depthWrite: false,
      }));
      const mesh = new Mesh(geometry, material);
      // Around whatever position the camera has, and behind the 3D skybox.
      mesh.frustumCulled = false;
      mesh.renderOrder = -Number.MAX_SAFE_INTEGER;
      scene.add(mesh);
    }
    // A backdrop: the cutaway does not cut it.
    const reference = sky === null ? null : new Vector3(...sourcePoint(sky.reference));
    const origin = sky === null ? null : new Vector3(...sourcePoint(sky.camera.origin));
    const skyFog = sky === null ? fog : { ...fog, mapFogWorldScale: { value: sky.camera.scale },
      mapFogWorldOrigin: { value: reference!.clone().addScaledVector(origin!, -sky.camera.scale) } };
    const skyObjects = sky === null ? null : surfaces(sky.batches, {
      ...shared, reflective: cube !== null, uniforms: { ...common, ...sun(sky.sunDirection, sky.sunColor),
        ...skyFog, ...wind(sky.ambient), mapHasLocalIbl: { value: false },
      }, clipping: null,
      grid: { origin: sky.origin, step: sky.step }, worldScale: sky.camera.scale, sky: true,
    });
    if (skyObjects !== null) scene.add(skyObjects.root);
    environment(sky?.ambient, scene);
    const skyTextures = sky?.effectTextures;
    const layers = sky?.effects?.layers.filter((layer) => skyTextures?.has(layer.params.colorTexture)) ?? [];
    const effects = layers.length === 0 ? null : own(new SkyEffectsRenderer({ layers }, {
      texture: (path, role) => {
        const index = skyTextures!.get(path);
        if (index === undefined) return null;
        const source = map.textures[index]!;
        const needed = textureExtension(source.encoding, role === 'color');
        if (needed !== null) extensions.add(needed);
        return source;
      },
      ...(hasFog ? { fog: skyFog } : {}),
    }));
    let feathered: Scene | null = null;
    if (effects !== null) {
      scene.add(effects.root);
      timed.push((seconds) => effects.update(seconds));
      if (effects.featheredRoot.children.length > 0) {
        feathered = new Scene();
        feathered.add(effects.featheredRoot);
      }
    }
    background = {
      scene, effects, feathered,
      aim: (camera, target) => {
        (fog['mapSkyAtmosphereEye']!.value as Vector3).copy(camera.position);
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
    localIbl,
    fog,
    environmentBrdf: brdf,
    waterOpaqueScene,
    hasWater: map.batches.some((batch) => map.materials[batch.material]!.water !== null),
    sunCasters: { root: shadowRoot, setView: mapVisibility(shadowSurfaces, clipping) },
    depthIsStatic: main.depthIsStatic,
    setTime: (seconds) => {
      mapTime.value = seconds;
      for (const move of timed) move(seconds);
    },
    setView: (camera) => {
      main.setView(camera);
      if (localLights !== null) {
        viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse);
        localLights.update(camera.position, lightFrustum.setFromProjectionMatrix(viewProjection));
      }
    },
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
