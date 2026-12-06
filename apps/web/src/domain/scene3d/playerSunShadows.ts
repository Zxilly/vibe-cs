import {
  AlwaysDepth, AttachedBindMode, Box3, DepthTexture, DoubleSide, Frustum, Group, LessEqualCompare, LinearFilter,
  Matrix4, Mesh, NearestFilter, OrthographicCamera, PlaneGeometry, RedFormat, Scene, SkinnedMesh, Texture,
  UnsignedIntType, Vector2, Vector3, Vector4, WebGLCoordinateSystem, WebGPUCoordinateSystem,
  type Material, type Object3D, type PerspectiveCamera, type Plane,
} from 'three';
import {
  Fn, If, abs, clamp, cos, dot, float, fract, mat2, max, min, mix, positionGeometry, screenCoordinate, sin, smoothstep,
  texture, uniform, uv, vec2, vec3, vec4,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, RenderTarget, type Node, type TextureNode, type UniformNode, type WebGPURenderer,
} from 'three/webgpu';
import type { MapSceneObjects } from './mapSceneObjects';

export const PLAYER_SUN_SHADOW_SIZE = 2048;
export const PLAYER_SUN_SHADOW_FAR_SIZE = 1024;

const SUN_SHADOW_CONFIG = {
  nearSize: PLAYER_SUN_SHADOW_SIZE,
  farSize: PLAYER_SUN_SHADOW_FAR_SIZE,
  atlasWidth: PLAYER_SUN_SHADOW_FAR_SIZE + PLAYER_SUN_SHADOW_SIZE,
  receiverDistance: 700,
  nearReceiverDistance: 144,
  cascadeCrossfade: 32,
  shadowReach: 650,
  padding: 8,
  extentStep: 32,
  cacheMargin: 0.125,
  xyFade: 0.035,
  depthFade: 0.02,
  pcfTapCount: 12,
  coarseTapCount: 4,
  coarseEdgeSmoothMax: 0.75,
  // Sample all four quadrants first. Continuous penumbrae take the full disk.
  vogelOrder: [3, 1, 7, 5, 0, 2, 4, 6, 8, 9, 10, 11] as const,
  slopeBiasScale: 0.12,
  slopeDepthScale: 0.5,
  slopeClamp: 4.0,
  normalOffsetGrazing: 0.38,
  normalOffsetDirect: 0.08,
  penumbraMinTexels: 0.85,
  penumbraMaxTexels: 4.0,
  penumbraCasterDistance: 150,
  defaultAngularDiameterDeg: 0.53,
  sunUpPoleThreshold: 0.99,
  sunLengthSqEpsilon: 1e-8,
  cameraNear: 1,
  scaleEpsilon: 1e-6,
  ign: {
    tau: 6.2831853,
    multiplier: 52.9829189,
    dotX: 0.06711056,
    dotY: 0.00583715,
  },
} as const;

const VOGEL_OFFSETS: readonly (readonly [number, number])[] = SUN_SHADOW_CONFIG.vogelOrder.map((index) => {
  const radius = Math.sqrt((index + 0.5) / SUN_SHADOW_CONFIG.pcfTapCount);
  const angle = index * Math.PI * (3 - Math.sqrt(5));
  return [radius * Math.cos(angle), radius * Math.sin(angle)] as const;
});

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

export interface PlayerSunShadowUniforms {
  readonly playerSunShadowEnabled: UniformNode<'bool', boolean>;
  readonly playerSunShadowDepth: TextureNode<'float'>;
  readonly playerSunShadowMatrix: UniformNode<'mat4', Matrix4>;
  readonly playerSunShadowBiasScale: UniformNode<'vec2', Vector2>;
  readonly playerSunShadowNearMatrix: UniformNode<'mat4', Matrix4>;
  readonly playerSunShadowNearBiasScale: UniformNode<'vec2', Vector2>;
  readonly playerSunShadowDirection: UniformNode<'vec3', Vector3>;
  readonly playerSunShadowRight: UniformNode<'vec3', Vector3>;
  readonly playerSunShadowUp: UniformNode<'vec3', Vector3>;
  readonly playerSunShadowViewDepth: UniformNode<'vec4', Vector4>;
  readonly playerSunShadowCrossfade: UniformNode<'vec2', Vector2>;
  readonly playerSunShadowPenumbra: UniformNode<'float', number>;
}

const tslSunShadowCoverage = Fn(([uvz]: [Node<'vec3'>]): Node<'float'> => {
  const edge = min(uvz, vec3(1.0).sub(uvz));
  return smoothstep(0.0, SUN_SHADOW_CONFIG.xyFade, min(edge.x, edge.y))
    .mul(smoothstep(0.0, SUN_SHADOW_CONFIG.depthFade, edge.z));
});

/**
 * Evaluates dual-cascade player + dynamic sun shadow visibility in `[0, 1]`
 * using 12-tap Vogel PCF with an early 4-quadrant out-of-penumbra check.
 */
export function tslPlayerSunShadowVisibility(
  worldPosNode: Node<'vec3'>,
  normalNode: Node<'vec3'>,
  sunShadowUniforms: PlayerSunShadowUniforms,
): Node<'float'> {
  const inverseAtlasSize = vec2(1 / SUN_SHADOW_CONFIG.atlasWidth, 1 / SUN_SHADOW_CONFIG.nearSize);

  const shadowTap = Fn(
    ([uvz, slope, bias, tile, offset]: [Node<'vec3'>, Node<'vec2'>, Node<'float'>, Node<'vec2'>, Node<'vec2'>]): Node<'float'> => {
      // Clamp the bilinear footprint to the initialized depth tile in both axes.
      const pixel = clamp(uvz.xy.mul(tile.y).add(offset), float(0.5), tile.y.sub(0.5));
      const sampleUv = pixel.add(vec2(tile.x, 0.0)).mul(inverseAtlasSize);
      const referenceDepth = clamp(uvz.z.add(dot(slope, offset)).sub(bias), 0.0, 1.0);
      return sunShadowUniforms.playerSunShadowDepth.sample(sampleUv).compare(referenceDepth);
    },
  );

  const filterCascade = Fn(
    ([uvz, scale, receiverSlope, rotation, tile]: [Node<'vec3'>, Node<'vec2'>, Node<'vec2'>, Node<'vec2'>, Node<'vec2'>]): Node<'float'> => {
      const slope = receiverSlope.mul(scale.y);
      const bias = float(SUN_SHADOW_CONFIG.slopeBiasScale).mul(scale.y)
        .add(float(SUN_SHADOW_CONFIG.slopeDepthScale).mul(dot(abs(slope), vec2(1.0))));
      const radius = clamp(
        sunShadowUniforms.playerSunShadowPenumbra.div(max(scale.x, SUN_SHADOW_CONFIG.scaleEpsilon)),
        SUN_SHADOW_CONFIG.penumbraMinTexels,
        SUN_SHADOW_CONFIG.penumbraMaxTexels,
      );
      const axis = rotation.mul(radius);
      const disk = mat2(axis, vec2(axis.y.negate(), axis.x));

      const sum = float(0.0).toVar();
      for (let i = 0; i < SUN_SHADOW_CONFIG.coarseTapCount; i += 1) {
        const [ox, oy] = VOGEL_OFFSETS[i]!;
        sum.addAssign(shadowTap(uvz, slope, bias, tile, disk.mul(vec2(ox, oy))));
      }
      const coarseScale = 1 / SUN_SHADOW_CONFIG.coarseTapCount;
      const result = sum.mul(coarseScale).toVar();
      If(sum.greaterThan(0.0).and(sum.lessThan(SUN_SHADOW_CONFIG.coarseTapCount)), () => {
        const edgeWeight = smoothstep(
          0.0,
          SUN_SHADOW_CONFIG.coarseEdgeSmoothMax,
          min(sum, float(SUN_SHADOW_CONFIG.coarseTapCount).sub(sum)),
        );
        const coarseVisibility = sum.mul(coarseScale);
        for (let i = SUN_SHADOW_CONFIG.coarseTapCount; i < SUN_SHADOW_CONFIG.pcfTapCount; i += 1) {
          const [ox, oy] = VOGEL_OFFSETS[i]!;
          sum.addAssign(shadowTap(uvz, slope, bias, tile, disk.mul(vec2(ox, oy))));
        }
        result.assign(mix(coarseVisibility, sum.div(SUN_SHADOW_CONFIG.pcfTapCount), edgeWeight));
      });
      return result;
    },
  );

  const evaluate = Fn(([worldPos, worldNormal]: [Node<'vec3'>, Node<'vec3'>]): Node<'float'> => {
    const out = float(1.0).toVar();
    If(sunShadowUniforms.playerSunShadowEnabled, () => {
      const noL = clamp(dot(worldNormal, sunShadowUniforms.playerSunShadowDirection), 0.0, 1.0);
      If(noL.greaterThan(0.0), () => {
        const slope = clamp(
          vec2(
            dot(worldNormal, sunShadowUniforms.playerSunShadowRight),
            dot(worldNormal, sunShadowUniforms.playerSunShadowUp),
          ).div(noL),
          -SUN_SHADOW_CONFIG.slopeClamp,
          SUN_SHADOW_CONFIG.slopeClamp,
        );
        const normalOffset = worldNormal.mul(
          mix(SUN_SHADOW_CONFIG.normalOffsetGrazing, SUN_SHADOW_CONFIG.normalOffsetDirect, noL),
        );
        const { ign } = SUN_SHADOW_CONFIG;
        const angle = float(ign.tau).mul(
          fract(float(ign.multiplier).mul(fract(dot(screenCoordinate.xy, vec2(ign.dotX, ign.dotY))))),
        );
        const rotation = vec2(cos(angle), sin(angle));

        const nearWeight = float(0.0).toVar();
        const nearVisibility = float(1.0).toVar();
        const viewDepth = dot(vec4(worldPos, 1.0), sunShadowUniforms.playerSunShadowViewDepth);
        const crossfade = sunShadowUniforms.playerSunShadowCrossfade;

        If(crossfade.y.greaterThan(0.0).and(viewDepth.lessThan(crossfade.y)), () => {
          const nearPos = worldPos.add(normalOffset.mul(sunShadowUniforms.playerSunShadowNearBiasScale.x));
          const nearUvz = sunShadowUniforms.playerSunShadowNearMatrix.mul(vec4(nearPos, 1.0)).xyz;
          nearWeight.assign(
            float(1.0).sub(smoothstep(crossfade.x, crossfade.y, viewDepth)).mul(tslSunShadowCoverage(nearUvz)),
          );
          If(nearWeight.greaterThan(0.0), () => {
            nearVisibility.assign(
              filterCascade(
                nearUvz,
                sunShadowUniforms.playerSunShadowNearBiasScale,
                slope,
                rotation,
                vec2(PLAYER_SUN_SHADOW_FAR_SIZE, PLAYER_SUN_SHADOW_SIZE),
              ),
            );
          });
        });

        If(nearWeight.greaterThanEqual(1.0), () => {
          out.assign(nearVisibility);
        }).Else(() => {
          const farPos = worldPos.add(normalOffset.mul(sunShadowUniforms.playerSunShadowBiasScale.x));
          const farUvz = sunShadowUniforms.playerSunShadowMatrix.mul(vec4(farPos, 1.0)).xyz;
          const coverage = tslSunShadowCoverage(farUvz);
          const visibility = float(1.0).toVar();
          If(coverage.greaterThan(0.0), () => {
            visibility.assign(
              mix(
                float(1.0),
                filterCascade(
                  farUvz,
                  sunShadowUniforms.playerSunShadowBiasScale,
                  slope,
                  rotation,
                  vec2(0.0, PLAYER_SUN_SHADOW_FAR_SIZE),
                ),
                coverage,
              ),
            );
          });
          out.assign(mix(visibility, nearVisibility, nearWeight));
        });
      });
    });
    return out;
  });

  return evaluate(worldPosNode, normalNode);
}

export interface PlayerShadowMesh {
  readonly mesh: Mesh;
  /** Supply authored alpha-test depth materials when the color material uses cutouts. */
  readonly depthMaterial?: Material | Material[];
}

export interface PlayerShadowCaster {
  /** Feet origin. Meshes must descend from this root, with a current pose even in POV. */
  readonly root: Object3D;
  readonly meshes: readonly PlayerShadowMesh[];
  /** Bounds in world units, including the held weapon pose envelope. */
  readonly radius: number;
  readonly height: number;
  active: boolean;
}

export type PlayerSunShadowMesh = PlayerShadowMesh;
export type PlayerSunShadowCaster = PlayerShadowCaster;

interface ShadowMesh {
  readonly source: Mesh;
  readonly proxy: Mesh;
}

interface ShadowCaster {
  readonly source: PlayerShadowCaster;
  readonly meshes: readonly ShadowMesh[];
}

/** The POV exception applies only to the actor root. Hidden weapon alternatives stay hidden. */
function visibleFromRoot(mesh: Object3D, root: Object3D): boolean {
  let object: Object3D | null = mesh;
  while (object !== root) {
    if (object === null || !object.visible) return false;
    object = object.parent;
  }
  return true;
}

function shadowTarget(width: number, height = width): RenderTarget {
  const depthTexture = new DepthTexture(width, height, UnsignedIntType);
  depthTexture.minFilter = depthTexture.magFilter = NearestFilter;
  return new RenderTarget(width, height, {
    format: RedFormat,
    minFilter: NearestFilter,
    magFilter: NearestFilter,
    depthTexture,
  });
}

/** Fullscreen TSL depth-only copy from a cached static cascade into its atlas viewport. */
class ShadowDepthCopy {
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera(-1, 1, 1, -1, 0, 1);
  private readonly quad: Mesh<PlaneGeometry, MeshBasicNodeMaterial>;

  constructor(depth: DepthTexture) {
    const material = new MeshBasicNodeMaterial({
      depthFunc: AlwaysDepth,
      depthWrite: true,
      colorWrite: false,
    });
    material.vertexNode = vec4(positionGeometry.xy, 0.0, 1.0);
    material.depthNode = texture(depth, uv()).r;
    material.colorNode = vec4(0.0);
    this.quad = new Mesh(new PlaneGeometry(2, 2), material);
    this.quad.frustumCulled = false;
    this.scene.add(this.quad);
  }

  render(renderer: WebGPURenderer): void {
    renderer.render(this.scene, this.camera);
  }

  dispose(): void {
    this.quad.geometry.dispose();
    this.quad.material.dispose();
  }
}

class ShadowCascade {
  readonly matrix = uniform(new Matrix4());
  readonly biasScale = uniform(new Vector2());
  readonly camera = new OrthographicCamera();
  readonly cachedReceivers = new Box3();
  staticTarget: RenderTarget | null = null;
  depthCopy: ShadowDepthCopy | null = null;
  staticValid = false;
  combinedIsStatic = false;

  constructor(readonly atlasX: number, readonly size: number) {}

  invalidate(): void {
    this.staticValid = this.combinedIsStatic = false;
  }

  dispose(): void {
    this.depthCopy?.dispose();
    this.staticTarget?.dispose();
  }
}

function materialMap(material: Material): Texture | null {
  return 'map' in material && material.map instanceof Texture ? material.map : null;
}

/**
 * Composite cached map depth and posed actors on two texel-snapped grids.
 * Register on actor/weapon-set changes.
 * Shadow-only meshes share skeletons and geometry and leave the color graph untouched.
 */
export class PlayerSunShadowPass {
  // A single comparison sampler leaves texture units available to map materials.
  private readonly combinedTarget = shadowTarget(SUN_SHADOW_CONFIG.atlasWidth, SUN_SHADOW_CONFIG.nearSize);
  private readonly worldCascade = new ShadowCascade(0, SUN_SHADOW_CONFIG.farSize);
  private readonly nearCascade = new ShadowCascade(SUN_SHADOW_CONFIG.farSize, SUN_SHADOW_CONFIG.nearSize);
  private readonly cascades = [this.worldCascade, this.nearCascade];
  private readonly right = new Vector3();
  private readonly up = new Vector3();
  readonly depthTexture = this.combinedTarget.depthTexture!;
  readonly uniforms: PlayerSunShadowUniforms;
  private readonly actorScene = new Scene();
  private readonly staticScene = new Scene();
  private readonly actorMeshes = new Group();
  private world: MapSceneObjects['sunCasters'] | null = null;
  private cacheRenderer: WebGPURenderer | null = null;
  private readonly cachedSun = new Vector3();
  private readonly cutPlanes = new Map<Plane, Plane>();
  private readonly depthMaterial = new MeshBasicNodeMaterial({ side: DoubleSide, colorWrite: false });
  private readonly materialCache = new Map<Material, MeshBasicNodeMaterial>();
  private readonly point = new Vector3();
  private readonly cornerRay = new Vector3();
  private readonly viewPoint = new Vector3();
  private readonly receiverMin = new Vector3();
  private readonly receiverMax = new Vector3();
  private readonly casterMin = new Vector3();
  private readonly casterMax = new Vector3();
  private readonly lightBasis = new Matrix4();
  private readonly receiverFrustum = new Frustum();
  private readonly viewProjection = new Matrix4();
  private casters: readonly ShadowCaster[] = [];

  constructor() {
    this.depthTexture.compareFunction = LessEqualCompare;
    this.depthTexture.minFilter = this.depthTexture.magFilter = LinearFilter;
    this.uniforms = {
      playerSunShadowEnabled: uniform(false),
      playerSunShadowDepth: texture<'float'>(this.depthTexture),
      playerSunShadowMatrix: this.worldCascade.matrix,
      playerSunShadowBiasScale: this.worldCascade.biasScale,
      playerSunShadowNearMatrix: this.nearCascade.matrix,
      playerSunShadowNearBiasScale: this.nearCascade.biasScale,
      playerSunShadowDirection: uniform(new Vector3()),
      playerSunShadowRight: uniform(this.right),
      playerSunShadowUp: uniform(this.up),
      playerSunShadowViewDepth: uniform(new Vector4()),
      playerSunShadowCrossfade: uniform(new Vector2()),
      playerSunShadowPenumbra: uniform(0),
    };
    this.combinedTarget.scissorTest = true;
    this.actorScene.add(this.actorMeshes);
    this.setAngularDiameter(SUN_SHADOW_CONFIG.defaultAngularDiameterDeg);
  }

  setAngularDiameter(degrees: number): void {
    // Convert the angular radius to a world-space footprint at a representative
    // caster distance, then convert to texels independently in each cascade.
    this.uniforms.playerSunShadowPenumbra.value = SUN_SHADOW_CONFIG.penumbraCasterDistance * Math.tan(degrees * Math.PI / 360);
  }

  setWorld(world: MapSceneObjects['sunCasters'] | null): void {
    this.world?.root.removeFromParent();
    this.world?.dynamicRoot.removeFromParent();
    this.world = world;
    this.cutPlanes.clear();
    if (world !== null) {
      this.staticScene.add(world.root);
      this.actorScene.add(world.dynamicRoot);
      // Scene3DRenderer mutates the shared cutaway plane in place.
      const registerPlanes = (object: Object3D) => {
        if (!(object instanceof Mesh)) return;
        const materials = Array.isArray(object.material) ? object.material : [object.material];
        for (const material of materials) {
          for (const plane of material.clippingPlanes ?? []) {
            if (!this.cutPlanes.has(plane)) this.cutPlanes.set(plane, plane.clone());
          }
        }
      };
      world.root.traverse(registerPlanes);
      world.dynamicRoot.traverse(registerPlanes);
    }
    for (const cascade of this.cascades) cascade.invalidate();
    this.uniforms.playerSunShadowEnabled.value = false;
  }

  setCasters(casters: readonly PlayerShadowCaster[]): void {
    this.actorMeshes.clear();
    this.uniforms.playerSunShadowEnabled.value = false;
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
        // Bounds of a registered actor include all poses. Static geometry bounds do not.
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

  /** sunDirection points from a receiver towards the sun, in Three world space. */
  render(renderer: WebGPURenderer, camera: PerspectiveCamera, sunDirection: Vector3, povRoot: Object3D | null = null): boolean {
    if (this.cacheRenderer !== renderer) {
      // Initialize both atlas regions before a draw that skips sun sampling.
      renderer.initRenderTarget(this.combinedTarget);
      for (const cascade of this.cascades) cascade.invalidate();
      this.cacheRenderer = renderer;
    }
    const { playerSunShadowEnabled: enabled, playerSunShadowDirection: { value: sun } } = this.uniforms;
    enabled.value = false;
    const lengthSq = sunDirection.lengthSq();
    if (!Number.isFinite(lengthSq) || lengthSq < SUN_SHADOW_CONFIG.sunLengthSqEpsilon
      || (this.world === null && !this.casters.some(({ source }) => source.active))) return false;
    sun.copy(sunDirection).multiplyScalar(1 / Math.sqrt(lengthSq));
    if (Math.abs(sun.y) > SUN_SHADOW_CONFIG.sunUpPoleThreshold) this.right.set(1, 0, 0);
    else this.right.set(0, 1, 0);
    this.right.cross(sun).normalize();
    this.up.crossVectors(sun, this.right);
    this.lightBasis.makeBasis(this.right, this.up, sun);
    camera.updateWorldMatrix(true, false);
    this.receiverFrustum.setFromProjectionMatrix(
      this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse),
      camera.coordinateSystem,
    );
    const view = camera.matrixWorldInverse.elements;
    this.uniforms.playerSunShadowViewDepth.value.set(-view[2], -view[6], -view[10], -view[14]);
    const split = this.world === null ? 0 : Math.min(SUN_SHADOW_CONFIG.nearReceiverDistance, camera.far);
    this.uniforms.playerSunShadowCrossfade.value.set(Math.max(0, split - SUN_SHADOW_CONFIG.cascadeCrossfade), split);

    let projectionChanged = !this.cachedSun.equals(sun);
    for (const [plane, cached] of this.cutPlanes) {
      if (cached.equals(plane)) continue;
      cached.copy(plane);
      projectionChanged = true;
    }
    if (projectionChanged) {
      for (const cascade of this.cascades) cascade.invalidate();
      this.cachedSun.copy(sun);
    }
    const previousTarget = renderer.getRenderTarget();
    const previousFace = renderer.getActiveCubeFace();
    const previousMip = renderer.getActiveMipmapLevel();
    const previousMrt = renderer.getMRT?.() ?? null;
    const autoClear = renderer.autoClear;
    const xr = renderer.xr.enabled;
    renderer.xr.enabled = false;
    renderer.autoClear = false;
    if (previousMrt !== null) renderer.setMRT?.(null);
    try {
      this.fitReceiverBounds(camera, SUN_SHADOW_CONFIG.receiverDistance);
      const hasWorldDepth = this.renderCascade(renderer, this.worldCascade, sun, povRoot);
      if (split > 0) {
        this.fitReceiverBounds(camera, split);
        this.renderCascade(renderer, this.nearCascade, sun, povRoot);
      }
      enabled.value = hasWorldDepth;
      return hasWorldDepth;
    } finally {
      if (previousMrt !== null) renderer.setMRT?.(previousMrt);
      if (renderer.getRenderTarget() !== previousTarget) renderer.setRenderTarget(previousTarget, previousFace, previousMip);
      renderer.autoClear = autoClear;
      renderer.xr.enabled = xr;
    }
  }

  private renderCascade(
    renderer: WebGPURenderer, cascade: ShadowCascade, sun: Vector3, povRoot: Object3D | null,
  ): boolean {
    this.casterMin.setScalar(Infinity);
    this.casterMax.setScalar(-Infinity);
    let hasCaster = false;
    for (let i = 0; i < this.casters.length; i++) {
      const caster = this.casters[i]!;
      const { root, active, height, radius } = caster.source;
      let eligible = active && (root.visible || root === povRoot);
      if (eligible) {
        root.updateWorldMatrix(true, false);
        this.point.setFromMatrixPosition(root.matrixWorld);
        this.point.y += height * 0.5;
        eligible = root === povRoot || this.receiverFrustum.planes.every((plane) => {
          const { normal } = plane;
          const support = Math.hypot(normal.x, normal.z) * radius + Math.abs(normal.y) * height * 0.5;
          return plane.distanceToPoint(this.point) + support + Math.max(0, -normal.dot(sun) * SUN_SHADOW_CONFIG.shadowReach) >= 0;
        });
        this.toLightSpace(this.point);
      }
      const dx = Math.hypot(this.right.x, this.right.z) * radius + Math.abs(this.right.y) * height * 0.5;
      const dy = Math.hypot(this.up.x, this.up.z) * radius + Math.abs(this.up.y) * height * 0.5;
      const dz = Math.hypot(sun.x, sun.z) * radius + Math.abs(sun.y) * height * 0.5;
      const { x, y, z } = this.point;
      eligible &&= x + dx >= this.receiverMin.x && x - dx <= this.receiverMax.x
        && y + dy >= this.receiverMin.y && y - dy <= this.receiverMax.y
        && z + dz >= this.receiverMin.z && z - dz - SUN_SHADOW_CONFIG.shadowReach <= this.receiverMax.z;
      let draws = false;
      for (let j = 0; j < caster.meshes.length; j++) {
        const { source, proxy } = caster.meshes[j]!;
        proxy.visible = eligible && visibleFromRoot(source, root);
        if (!proxy.visible) continue;
        if (!draws) root.updateWorldMatrix(false, true);
        draws = true;
        proxy.matrixWorld.copy(source.matrixWorld);
        if (source instanceof SkinnedMesh && proxy instanceof SkinnedMesh) {
          proxy.skeleton = source.skeleton;
          proxy.bindMatrix.copy(source.bindMatrix);
          if (source.bindMode === AttachedBindMode) proxy.bindMatrixInverse.copy(source.matrixWorld).invert();
          else proxy.bindMatrixInverse.copy(source.bindMatrixInverse);
        }
      }
      if (!draws) continue;
      hasCaster = true;
      this.casterMin.min(this.point.set(x - dx, y - dy, z - dz));
      this.casterMax.max(this.point.set(x + dx, y + dy, z + dz));
    }
    const world = this.world;
    if (world === null && !hasCaster) return false;
    const hasMovingDepth = hasCaster || (world?.dynamicRoot.children.some((prop) => prop.visible) ?? false);
    const coordinateSystem = renderer.coordinateSystem ?? WebGLCoordinateSystem;
    if (world === null) {
      this.fitShadowCamera(cascade, false, coordinateSystem);
      this.bindCascade(renderer, cascade);
      renderer.clear(false, true, false);
    } else {
      const redrawStatic = !cascade.staticValid || !cascade.cachedReceivers.containsPoint(this.receiverMin)
        || !cascade.cachedReceivers.containsPoint(this.receiverMax);
      if (!redrawStatic && !hasMovingDepth && cascade.combinedIsStatic) return true;

      const staticTarget = cascade.staticTarget ??= shadowTarget(cascade.size);
      if (redrawStatic) {
        cascade.invalidate();
        this.fitShadowCamera(cascade, true, coordinateSystem);
        world.setView(cascade.camera);
        renderer.setRenderTarget(staticTarget);
        renderer.clear(false, true, false);
        renderer.render(this.staticScene, cascade.camera);
        cascade.staticValid = true;
      }
      cascade.combinedIsStatic = false;
      this.copyStaticDepth(renderer, cascade, staticTarget.depthTexture!);
      cascade.combinedIsStatic = !hasMovingDepth;
    }
    if (hasMovingDepth) renderer.render(this.actorScene, cascade.camera);
    return true;
  }

  private bindCascade(renderer: WebGPURenderer, cascade: ShadowCascade): void {
    const { combinedTarget: target } = this;
    target.viewport.set(cascade.atlasX, 0, cascade.size, cascade.size);
    target.scissor.copy(target.viewport);
    renderer.setRenderTarget(target);
  }

  private copyStaticDepth(renderer: WebGPURenderer, cascade: ShadowCascade, depth: DepthTexture): void {
    this.bindCascade(renderer, cascade);
    (cascade.depthCopy ??= new ShadowDepthCopy(depth)).render(renderer);
  }

  private toLightSpace(point: Vector3): void {
    point.set(point.dot(this.right), point.dot(this.up), point.dot(this.uniforms.playerSunShadowDirection.value));
  }

  private fitReceiverBounds(camera: PerspectiveCamera, distance: number): void {
    this.receiverMin.setScalar(Infinity);
    this.receiverMax.setScalar(-Infinity);
    const far = Math.min(camera.far, Math.max(distance, camera.near));
    for (let y = -1; y <= 1; y += 2) {
      for (let x = -1; x <= 1; x += 2) {
        this.cornerRay.set(x, y, 0).applyMatrix4(camera.projectionMatrixInverse);
        for (let plane = 0; plane < 2; plane++) {
          const dist = plane === 0 ? camera.near : far;
          this.viewPoint.copy(this.cornerRay).multiplyScalar(-dist / this.cornerRay.z).applyMatrix4(camera.matrixWorld);
          this.toLightSpace(this.viewPoint);
          this.receiverMin.min(this.viewPoint);
          this.receiverMax.max(this.viewPoint);
        }
      }
    }
  }

  private fitShadowCamera(
    cascade: ShadowCascade,
    withWorld: boolean,
    coordinateSystem: typeof WebGLCoordinateSystem | typeof WebGPUCoordinateSystem,
  ): void {
    const { camera } = cascade;
    const minPt = withWorld ? this.receiverMin : this.casterMin;
    const maxPt = withWorld ? this.receiverMax : this.casterMax;
    const { cacheMargin, padding, extentStep, shadowReach, cameraNear, xyFade, depthFade } = SUN_SHADOW_CONFIG;
    const span = Math.max(maxPt.x - minPt.x, maxPt.y - minPt.y);
    const extent = Math.ceil((span * (withWorld ? 1 + 2 * cacheMargin : 1) + 2 * padding) / extentStep) * extentStep;
    const texel = extent / cascade.size;
    const x = Math.round((minPt.x + maxPt.x) * 0.5 / texel) * texel;
    const y = Math.round((minPt.y + maxPt.y) * 0.5 / texel) * texel;
    const depthMargin = padding + (withWorld ? (maxPt.z - minPt.z + shadowReach) * cacheMargin : 0);
    const z = maxPt.z + depthMargin + (withWorld ? shadowReach : 0);
    const receiverDepth = withWorld ? minPt.z : Math.min(minPt.z, Math.max(this.receiverMin.z, minPt.z - shadowReach));
    camera.coordinateSystem = coordinateSystem;
    camera.left = camera.bottom = -extent * 0.5;
    camera.right = camera.top = extent * 0.5;
    camera.near = cameraNear;
    camera.far = z - receiverDepth + depthMargin;
    camera.position.set(x, y, z).applyMatrix4(this.lightBasis);
    camera.quaternion.setFromRotationMatrix(this.lightBasis);
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
    const clipToTexture = coordinateSystem === WebGPUCoordinateSystem ? clipToTextureWebGpu : clipToTextureWebGl;
    cascade.matrix.value.copy(clipToTexture).multiply(camera.projectionMatrix).multiply(camera.matrixWorldInverse);
    cascade.biasScale.value.set(texel, texel / (camera.far - camera.near));
    if (withWorld) {
      // Keep active receivers clear of the fade and retain the full upstream caster reach.
      const interior = extent * (0.5 - xyFade) - texel;
      const depthInset = (camera.far - camera.near) * depthFade + texel;
      cascade.cachedReceivers.min.set(x - interior, y - interior, z - camera.far + depthInset);
      cascade.cachedReceivers.max.set(x + interior, y + interior, z - camera.near - Math.max(shadowReach, depthInset));
    }
  }

  dispose(): void {
    this.setWorld(null);
    this.setCasters([]);
    this.cacheRenderer = null;
    for (const cascade of this.cascades) cascade.dispose();
    this.combinedTarget.dispose();
    this.depthMaterial.dispose();
  }
}
