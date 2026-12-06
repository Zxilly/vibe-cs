import {
  AttachedBindMode, DepthTexture, DoubleSide, Group, LessEqualCompare, LinearFilter, Matrix4, Mesh,
  NearestFilter, PerspectiveCamera, RedFormat, Scene, SkinnedMesh, Texture, UnsignedIntType, Vector3, Vector4,
  WebGLCoordinateSystem, WebGPUCoordinateSystem,
  type Material, type Object3D,
} from 'three';
import {
  Fn, If, Loop, clamp, float, int, min, mix, select, smoothstep, texture, uniform, uniformArray, vec2, vec3, vec4,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, RenderTarget, type Node, type TextureNode, type UniformArrayNode, type UniformNode,
  type WebGPURenderer,
} from 'three/webgpu';

import type { BakedLocalLight } from './mapLocalLights';
import type { PlayerShadowCaster } from './playerSunShadows';
import { sourcePoint } from './sceneMath';

export const PLAYER_LOCAL_SHADOW_TILE = 512;
export const PLAYER_LOCAL_SHADOW_ATLAS_SIZE = 1024;
export const MAX_LOCAL_DYNAMIC_SHADOWS = 4;

const LIGHT_KIND = {
  omni: 'Omni',
  rect: 'Rect',
  spot: 'Spot',
  barn: 'Barn',
} as const satisfies Record<string, BakedLocalLight['kind']>;

const LOCAL_SHADOW_CONFIG = {
  tileSize: PLAYER_LOCAL_SHADOW_TILE,
  atlasSize: PLAYER_LOCAL_SHADOW_ATLAS_SIZE,
  maxSlots: MAX_LOCAL_DYNAMIC_SHADOWS,
  emptySlot: -1,
  fov: {
    omniDeg: 95,
    rectDeg: 110,
    spotDefaultDeg: 90,
    spotMinDeg: 20,
    spotMaxDeg: 150,
    barnMinDeg: 30,
    barnMaxDeg: 140,
    spotCullMaxDeg: 179,
    fullConeDeg: 180,
  },
  camera: {
    aspect: 1,
    minNear: 4,
    maxNear: 16,
    nearRangeScale: 0.02,
    minFarMargin: 16,
    defaultFar: 512,
    upPoleThreshold: 0.98,
    dirLengthSqEpsilon: 1e-6,
    selectDirLengthSqEpsilon: 1e-8,
    minRange: 1,
  },
  shading: {
    depthBias: 0.0015,
    normalOffset: 1.5,
    edgeFade: 0.04,
    depthFade: 0.02,
    clipWEpsilon: 1e-5,
  },
  pcfOffsets: [
    [-0.75, -0.25],
    [0.25, -0.75],
    [0.75, 0.25],
    [-0.25, 0.75],
  ] as const satisfies readonly (readonly [number, number])[],
  atlasTiles: [
    [0, 0, 0.5, 0.5],
    [0.5, 0, 0.5, 0.5],
    [0, 0.5, 0.5, 0.5],
    [0.5, 0.5, 0.5, 0.5],
  ] as const satisfies readonly (readonly [number, number, number, number])[],
} as const;

const clipToTextureWebGl = new Matrix4().set(
  0.5, 0, 0, 0.5,
  0, 0.5, 0, 0.5,
  0, 0, 0.5, 0.5,
  0, 0, 0, 1,
);

const clipToTextureWebGpu = new Matrix4().set(
  0.5, 0, 0, 0.5,
  0, 0.5, 0, 0.5,
  0, 0, 1, 0,
  0, 0, 0, 1,
);

export interface PlayerLocalShadowUniforms {
  readonly mapLocalShadowCount: UniformNode<'int', number>;
  readonly mapLocalShadowDepth: TextureNode;
  readonly mapLocalShadowMatrices: UniformArrayNode<'mat4'>;
  readonly mapLocalShadowSlots: UniformNode<'vec4', Vector4>;
  readonly mapLocalShadowTiles: UniformArrayNode<'vec4'>;
}

/**
 * Evaluates 4-tap PCF dynamic player shadow visibility in `[0, 1]` for a given
 * active local light row index (`0..MAX_BAKED_LOCAL_LIGHTS - 1`).
 * Each tap is clamped strictly inside its 512×512 tile within the 1024×1024 2×2 atlas.
 */
export function tslLocalDynamicShadowVisibility(
  lightIndexNode: Node<'int'>,
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
  localShadowUniforms: PlayerLocalShadowUniforms,
): Node<'float'> {
  const invAtlas = float(1 / LOCAL_SHADOW_CONFIG.atlasSize);
  const halfTexel = float(0.5 / LOCAL_SHADOW_CONFIG.atlasSize);
  const { depthBias, normalOffset, edgeFade, depthFade, clipWEpsilon } = LOCAL_SHADOW_CONFIG.shading;
  const pcfWeight = 1 / LOCAL_SHADOW_CONFIG.pcfOffsets.length;

  const evaluate = Fn(
    ([lightIndex, worldPos, worldNormal]: [Node<'int'>, Node<'vec3'>, Node<'vec3'>]): Node<'float'> => {
      const visibility = float(1.0).toVar();
      If(localShadowUniforms.mapLocalShadowCount.greaterThan(0), () => {
        const target = float(lightIndex);
        const slots = localShadowUniforms.mapLocalShadowSlots;
        Loop({ start: int(0), end: int(LOCAL_SHADOW_CONFIG.maxSlots), type: 'int', condition: '<' }, ({ i }) => {
          If(i.lessThan(localShadowUniforms.mapLocalShadowCount), () => {
            const slotIndex = select(
              i.equal(0),
              slots.x,
              select(i.equal(1), slots.y, select(i.equal(2), slots.z, slots.w)),
            );
            If(slotIndex.equal(target), () => {
              const biasedPos = worldPos.add(worldNormal.mul(normalOffset));
              const clip = localShadowUniforms.mapLocalShadowMatrices.element(i).mul(vec4(biasedPos, 1.0));
              If(clip.w.greaterThan(clipWEpsilon), () => {
                const uvz = clip.xyz.div(clip.w);
                const edge = min(uvz, vec3(1.0).sub(uvz));
                const inside = min(edge.x, min(edge.y, edge.z));
                If(inside.greaterThan(0.0), () => {
                  const tile = localShadowUniforms.mapLocalShadowTiles.element(i);
                  const tileMin = tile.xy.add(halfTexel);
                  const tileMax = tile.xy.add(tile.zw).sub(halfTexel);
                  const baseUv = uvz.xy.mul(tile.zw).add(tile.xy);
                  const refDepth = clamp(uvz.z.sub(depthBias), 0.0, 1.0);
                  const sum = float(0.0).toVar();
                  for (const [ox, oy] of LOCAL_SHADOW_CONFIG.pcfOffsets) {
                    const tapUv = clamp(baseUv.add(vec2(ox, oy).mul(invAtlas)), tileMin, tileMax);
                    sum.addAssign(localShadowUniforms.mapLocalShadowDepth.sample(tapUv).compare(refDepth));
                  }
                  const fade = smoothstep(0.0, edgeFade, min(edge.x, edge.y))
                    .mul(smoothstep(0.0, depthFade, edge.z));
                  visibility.assign(mix(float(1.0), sum.mul(pcfWeight), fade));
                });
              });
            });
          });
        });
      });
      return visibility;
    },
  );

  return evaluate(lightIndexNode, worldPosNode, normalNode);
}

interface LocalShadowMesh {
  readonly source: Mesh;
  readonly proxy: Mesh;
}

interface LocalShadowCaster {
  readonly source: PlayerShadowCaster;
  readonly meshes: readonly LocalShadowMesh[];
}

interface ActiveCasterSample {
  readonly caster: LocalShadowCaster;
  readonly center: Vector3;
  readonly boundRadius: number;
}

interface LightCandidate {
  readonly lightIndex: number;
  readonly light: BakedLocalLight;
  readonly position: Vector3;
  readonly hasBakedShadow: boolean;
  readonly isDirectional: boolean;
  readonly minDistanceSq: number;
  readonly centroid: Vector3;
}

function visibleFromRoot(mesh: Object3D, root: Object3D): boolean {
  let object: Object3D | null = mesh;
  while (object !== root) {
    if (object === null || !object.visible) return false;
    object = object.parent;
  }
  return true;
}

function materialMap(material: Material): Texture | null {
  return 'map' in material && material.map instanceof Texture ? material.map : null;
}

function createAtlasTarget(): RenderTarget {
  const depthTexture = new DepthTexture(LOCAL_SHADOW_CONFIG.atlasSize, LOCAL_SHADOW_CONFIG.atlasSize, UnsignedIntType);
  depthTexture.compareFunction = LessEqualCompare;
  depthTexture.minFilter = depthTexture.magFilter = LinearFilter;
  const target = new RenderTarget(LOCAL_SHADOW_CONFIG.atlasSize, LOCAL_SHADOW_CONFIG.atlasSize, {
    format: RedFormat,
    minFilter: NearestFilter,
    magFilter: NearestFilter,
    depthTexture,
  });
  target.scissorTest = true;
  return target;
}

function lightFovDegrees(light: BakedLocalLight): number {
  const { fov } = LOCAL_SHADOW_CONFIG;
  if (light.kind === LIGHT_KIND.omni) return fov.omniDeg;
  if (light.kind === LIGHT_KIND.rect) return fov.rectDeg;
  if (light.kind === LIGHT_KIND.spot) {
    const outer = light.shapeSize.outerAngle;
    return Math.min(fov.spotMaxDeg, Math.max(fov.spotMinDeg, outer > 0 ? outer * 2 : fov.spotDefaultDeg));
  }
  // Barn light frustum half-angle from width/height + projection spread + shear.
  const shape = light.shapeSize;
  const scale = 1 + light.range * Math.max(0, shape.inverseNear);
  const halfW = shape.width * 0.5 * scale + Math.abs(shape.shear[0]);
  const halfH = shape.height * 0.5 * scale + Math.abs(shape.shear[1]);
  const halfSpan = Math.max(halfW, halfH);
  if (halfSpan <= 0 || light.range <= 0) return fov.omniDeg;
  return Math.min(fov.barnMaxDeg, Math.max(fov.barnMinDeg, (2 * Math.atan(halfSpan / light.range) * 180) / Math.PI));
}

/**
 * Renders up to 4 dynamic player shadow maps for active local indoor lights
 * into a single 1024×1024 (2×2 × 512×512) depth comparison atlas.
 */
export class PlayerLocalShadowPass {
  private readonly atlasTarget = createAtlasTarget();
  readonly depthTexture = this.atlasTarget.depthTexture!;
  private readonly matrices = Array.from({ length: LOCAL_SHADOW_CONFIG.maxSlots }, () => new Matrix4());
  private readonly tiles = LOCAL_SHADOW_CONFIG.atlasTiles.map(([x, y, z, w]) => new Vector4(x, y, z, w));
  readonly uniforms: PlayerLocalShadowUniforms;

  private readonly actorScene = new Scene();
  private readonly actorMeshes = new Group();
  private readonly shadowCamera = new PerspectiveCamera(
    LOCAL_SHADOW_CONFIG.fov.omniDeg,
    LOCAL_SHADOW_CONFIG.camera.aspect,
    LOCAL_SHADOW_CONFIG.camera.minNear,
    LOCAL_SHADOW_CONFIG.camera.defaultFar,
  );
  private readonly depthMaterial = new MeshBasicNodeMaterial({ side: DoubleSide, colorWrite: false });
  private readonly materialCache = new Map<Material, MeshBasicNodeMaterial>();
  private casters: readonly LocalShadowCaster[] = [];
  private enabled = false;
  private initializedRenderer: WebGPURenderer | null = null;

  private readonly lightDir = new Vector3();
  private readonly toCaster = new Vector3();
  private readonly lookTarget = new Vector3();

  constructor() {
    const empty = LOCAL_SHADOW_CONFIG.emptySlot;
    this.uniforms = {
      mapLocalShadowCount: uniform(0, 'int'),
      mapLocalShadowDepth: texture(this.depthTexture),
      mapLocalShadowMatrices: uniformArray(this.matrices, 'mat4'),
      mapLocalShadowSlots: uniform(new Vector4(empty, empty, empty, empty)),
      mapLocalShadowTiles: uniformArray(this.tiles, 'vec4'),
    };
    this.actorScene.add(this.actorMeshes);
  }

  get isEnabled(): boolean {
    return this.enabled;
  }

  setEnabled(enabled: boolean): void {
    this.enabled = enabled;
    if (!enabled) this.clearUniforms();
  }

  setCasters(casters: readonly PlayerShadowCaster[]): void {
    this.actorMeshes.clear();
    this.clearUniforms();
    const retained = new Set<Material>();
    this.casters = casters.map((source) => ({
      source,
      meshes: source.meshes.map(({ mesh, depthMaterial }) => {
        const fromColor = (material: Material): Material => {
          const map = materialMap(material);
          if (material.alphaTest === 0 && !material.transparent) return this.depthMaterial;
          retained.add(material);
          let depth = this.materialCache.get(material);
          if (depth === undefined) {
            depth = new MeshBasicNodeMaterial({
              map,
              alphaTest: material.alphaTest,
              side: DoubleSide,
              colorWrite: false,
            });
            depth.visible = material.alphaTest > 0;
            this.materialCache.set(material, depth);
          }
          return depth;
        };
        const depth = depthMaterial ?? (Array.isArray(mesh.material)
          ? mesh.material.map(fromColor) : fromColor(mesh.material));
        const material = Array.isArray(depth) && depth.every((group) => group === this.depthMaterial)
          ? this.depthMaterial : depth;
        const proxy = mesh instanceof SkinnedMesh
          ? new SkinnedMesh(mesh.geometry, material)
          : new Mesh(mesh.geometry, material);
        proxy.matrixAutoUpdate = false;
        proxy.matrixWorldAutoUpdate = false;
        proxy.frustumCulled = false;
        this.actorMeshes.add(proxy);
        return { source: mesh, proxy };
      }),
    }));
    for (const [material, depth] of this.materialCache) {
      if (!retained.has(material)) {
        depth.dispose();
        this.materialCache.delete(material);
      }
    }
  }

  render(
    renderer: WebGPURenderer,
    activeLights: readonly BakedLocalLight[],
    hiddenPov: Object3D | null = null,
  ): number {
    this.clearUniforms();
    if (!this.enabled || activeLights.length === 0 || this.casters.length === 0) return 0;

    const activeCasters: ActiveCasterSample[] = [];
    for (const caster of this.casters) {
      const { root, active, radius, height } = caster.source;
      if (!active || (!root.visible && root !== hiddenPov)) continue;
      root.updateWorldMatrix(true, false);
      const center = new Vector3().setFromMatrixPosition(root.matrixWorld);
      center.y += height * 0.5;
      activeCasters.push({ caster, center, boundRadius: Math.hypot(radius, height * 0.5) });
    }
    if (activeCasters.length === 0) return 0;

    const candidates = this.selectCandidates(activeLights, activeCasters);
    if (candidates.length === 0) return 0;

    if (this.initializedRenderer !== renderer) {
      renderer.initRenderTarget(this.atlasTarget);
      this.initializedRenderer = renderer;
    }

    const coordinateSystem = renderer.coordinateSystem ?? WebGLCoordinateSystem;
    const clipToTexture = coordinateSystem === WebGPUCoordinateSystem ? clipToTextureWebGpu : clipToTextureWebGl;
    const previousTarget = renderer.getRenderTarget();
    const previousFace = renderer.getActiveCubeFace();
    const previousMip = renderer.getActiveMipmapLevel();
    const previousMrt = renderer.getMRT?.() ?? null;
    const autoClear = renderer.autoClear;
    const xr = renderer.xr.enabled;
    renderer.xr.enabled = false;
    renderer.autoClear = false;
    if (previousMrt !== null) renderer.setMRT?.(null);

    const empty = LOCAL_SHADOW_CONFIG.emptySlot;
    const slotIndices: [number, number, number, number] = [empty, empty, empty, empty];
    let renderedCount = 0;

    try {
      for (let slot = 0; slot < candidates.length; slot += 1) {
        const candidate = candidates[slot]!;
        const draws = this.prepareCastersForLight(candidate, activeCasters, hiddenPov);
        if (!draws) continue;

        this.configureShadowCamera(candidate, coordinateSystem);
        this.matrices[renderedCount]!
          .copy(clipToTexture)
          .multiply(this.shadowCamera.projectionMatrix)
          .multiply(this.shadowCamera.matrixWorldInverse);
        slotIndices[renderedCount] = candidate.lightIndex;

        const col = renderedCount & 1;
        const row = renderedCount >> 1;
        const tile = LOCAL_SHADOW_CONFIG.tileSize;
        this.atlasTarget.viewport.set(col * tile, row * tile, tile, tile);
        this.atlasTarget.scissor.copy(this.atlasTarget.viewport);
        renderer.setRenderTarget(this.atlasTarget);
        renderer.clear(false, true, false);
        renderer.render(this.actorScene, this.shadowCamera);
        renderedCount += 1;
      }

      this.uniforms.mapLocalShadowSlots.value.set(...slotIndices);
      this.uniforms.mapLocalShadowCount.value = renderedCount;
      return renderedCount;
    } catch (error) {
      this.clearUniforms();
      throw error;
    } finally {
      if (previousMrt !== null) renderer.setMRT?.(previousMrt);
      if (renderer.getRenderTarget() !== previousTarget) {
        renderer.setRenderTarget(previousTarget, previousFace, previousMip);
      }
      renderer.autoClear = autoClear;
      renderer.xr.enabled = xr;
    }
  }

  dispose(): void {
    this.setCasters([]);
    this.initializedRenderer = null;
    this.atlasTarget.dispose();
    this.depthMaterial.dispose();
  }

  private clearUniforms(): void {
    const empty = LOCAL_SHADOW_CONFIG.emptySlot;
    this.uniforms.mapLocalShadowCount.value = 0;
    this.uniforms.mapLocalShadowSlots.value.set(empty, empty, empty, empty);
  }

  private selectCandidates(
    activeLights: readonly BakedLocalLight[],
    activeCasters: readonly ActiveCasterSample[],
  ): LightCandidate[] {
    const { camera, fov } = LOCAL_SHADOW_CONFIG;
    const candidates: LightCandidate[] = [];
    for (let i = 0; i < activeLights.length; i += 1) {
      const light = activeLights[i]!;
      if (!(light.range > camera.minRange)) continue;
      const position = new Vector3(...sourcePoint(light.position));
      const isDirectional = light.kind !== LIGHT_KIND.omni;
      if (isDirectional) {
        this.lightDir.set(...sourcePoint(light.direction));
        if (this.lightDir.lengthSq() < camera.selectDirLengthSqEpsilon) continue;
        this.lightDir.normalize();
      }
      const spotCos = light.kind === LIGHT_KIND.spot && light.shapeSize.outerAngle < fov.fullConeDeg
        ? Math.cos((Math.min(fov.spotCullMaxDeg, light.shapeSize.outerAngle) * Math.PI) / 180)
        : -1;

      let minDistanceSq = Infinity;
      let weightSum = 0;
      const centroid = new Vector3();

      for (const sample of activeCasters) {
        this.toCaster.subVectors(sample.center, position);
        const distSq = this.toCaster.lengthSq();
        const maxReach = light.range + sample.boundRadius;
        if (distSq > maxReach * maxReach) continue;

        const dist = Math.sqrt(distSq);
        if (isDirectional && dist > sample.boundRadius) {
          const forward = this.toCaster.dot(this.lightDir);
          if (forward + sample.boundRadius <= 0) continue;
          if (spotCos > -1 && forward < dist * spotCos - sample.boundRadius) continue;
        }

        if (distSq < minDistanceSq) minDistanceSq = distSq;
        const weight = 1 / (1 + dist / light.range);
        centroid.addScaledVector(sample.center, weight);
        weightSum += weight;
      }

      if (weightSum <= 0) continue;
      centroid.multiplyScalar(1 / weightSum);
      candidates.push({
        lightIndex: i,
        light,
        position,
        hasBakedShadow: light.bakedShadowIndex !== null,
        isDirectional,
        minDistanceSq,
        centroid,
      });
    }

    candidates.sort((a, b) => {
      if (a.hasBakedShadow !== b.hasBakedShadow) return a.hasBakedShadow ? -1 : 1;
      if (a.isDirectional !== b.isDirectional) return a.isDirectional ? -1 : 1;
      if (a.minDistanceSq !== b.minDistanceSq) return a.minDistanceSq - b.minDistanceSq;
      return a.lightIndex - b.lightIndex;
    });

    return candidates.slice(0, MAX_LOCAL_DYNAMIC_SHADOWS);
  }

  private prepareCastersForLight(
    candidate: LightCandidate,
    activeCasters: readonly ActiveCasterSample[],
    hiddenPov: Object3D | null,
  ): boolean {
    const activeSet = new Set<LocalShadowCaster>();
    for (const sample of activeCasters) {
      const maxReach = candidate.light.range + sample.boundRadius;
      if (sample.center.distanceToSquared(candidate.position) <= maxReach * maxReach) {
        activeSet.add(sample.caster);
      }
    }

    let anyVisible = false;
    for (const caster of this.casters) {
      const eligible = activeSet.has(caster);
      const { root } = caster.source;
      let updatedRoot = false;
      for (const { source, proxy } of caster.meshes) {
        const draw = eligible && (root.visible || root === hiddenPov) && visibleFromRoot(source, root);
        proxy.visible = draw;
        if (!draw) continue;
        if (!updatedRoot) {
          root.updateWorldMatrix(false, true);
          updatedRoot = true;
        }
        anyVisible = true;
        proxy.matrixWorld.copy(source.matrixWorld);
        if (source instanceof SkinnedMesh && proxy instanceof SkinnedMesh) {
          proxy.skeleton = source.skeleton;
          proxy.bindMatrix.copy(source.bindMatrix);
          if (source.bindMode === AttachedBindMode) proxy.bindMatrixInverse.copy(source.matrixWorld).invert();
          else proxy.bindMatrixInverse.copy(source.bindMatrixInverse);
        }
      }
    }
    return anyVisible;
  }

  private configureShadowCamera(
    candidate: LightCandidate,
    coordinateSystem: typeof WebGLCoordinateSystem | typeof WebGPUCoordinateSystem,
  ): void {
    const { light, position, centroid } = candidate;
    const { camera: cfg } = LOCAL_SHADOW_CONFIG;
    const camera = this.shadowCamera;
    camera.coordinateSystem = coordinateSystem;
    camera.fov = lightFovDegrees(light);
    camera.aspect = cfg.aspect;
    camera.near = Math.max(cfg.minNear, Math.min(cfg.maxNear, light.range * cfg.nearRangeScale));
    camera.far = Math.max(camera.near + cfg.minFarMargin, light.range);

    if (light.kind === LIGHT_KIND.omni) {
      this.lightDir.subVectors(centroid, position);
      if (this.lightDir.lengthSq() < cfg.dirLengthSqEpsilon) this.lightDir.set(0, -1, 0);
      else this.lightDir.normalize();
    } else {
      this.lightDir.set(...sourcePoint(light.direction));
      if (this.lightDir.lengthSq() < cfg.dirLengthSqEpsilon) this.lightDir.set(0, -1, 0);
      else this.lightDir.normalize();
    }

    if (Math.abs(this.lightDir.y) > cfg.upPoleThreshold) camera.up.set(1, 0, 0);
    else camera.up.set(0, 1, 0);
    camera.position.copy(position);
    this.lookTarget.copy(position).add(this.lightDir);
    camera.lookAt(this.lookTarget);
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
  }
}
