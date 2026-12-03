import {
  AlwaysDepth, AttachedBindMode, Box3, Camera, DepthTexture, DoubleSide, Frustum, Group, LessEqualCompare, LinearFilter, Matrix4, Mesh,
  MeshBasicMaterial, MeshDepthMaterial, NearestFilter, OrthographicCamera, PlaneGeometry, RedFormat, Scene, ShaderMaterial,
  SkinnedMesh, UnsignedIntType, Vector2, Vector3, Vector4, WebGLRenderTarget,
  type Material, type Object3D, type PerspectiveCamera, type Plane, type WebGLRenderer,
} from 'three';
import type { MapSceneObjects } from './mapSceneObjects';

export const PLAYER_SUN_SHADOW_SIZE = 2048;
export const PLAYER_SUN_SHADOW_FAR_SIZE = 1024;
const atlasWidth = PLAYER_SUN_SHADOW_FAR_SIZE + PLAYER_SUN_SHADOW_SIZE;
const receiverDistance = 700;
const nearReceiverDistance = 144;
const cascadeCrossfade = 32;
const shadowReach = 650;
const padding = 8;
const extentStep = 32;
const cacheMargin = 0.125;
const xyFade = 0.035;
const depthFade = 0.02;
const pcfTapCount = 12;
// Sample all four quadrants first. Continuous penumbrae take the full disk.
const vogelOrder = [3, 1, 7, 5, 0, 2, 4, 6, 8, 9, 10, 11];
const vogelTaps = vogelOrder.map((index) => {
  const radius = Math.sqrt((index + 0.5) / pcfTapCount);
  const angle = index * Math.PI * (3 - Math.sqrt(5));
  const x = (radius * Math.cos(angle)).toFixed(6);
  const y = (radius * Math.sin(angle)).toFixed(6);
  return `playerSunShadowTap(uvz, slope, bias, tile, disk * vec2(${x}, ${y}))`;
});

const clipToTexture = new Matrix4().set(
  0.5, 0, 0, 0.5,
  0, 0.5, 0, 0.5,
  0, 0, 0.5, 0.5,
  0, 0, 0, 1,
);

/** Bind PlayerSunShadowPass.uniforms to the receiver material. */
export const PLAYER_SUN_SHADOW_GLSL = `
uniform bool playerSunShadowEnabled;
uniform highp sampler2DShadow playerSunShadowDepth;
uniform mat4 playerSunShadowMatrix;
uniform mat4 playerSunShadowNearMatrix;
uniform vec2 playerSunShadowBiasScale;
uniform vec2 playerSunShadowNearBiasScale;
uniform vec3 playerSunShadowDirection;
uniform vec3 playerSunShadowRight;
uniform vec3 playerSunShadowUp;
uniform vec4 playerSunShadowViewDepth;
uniform vec2 playerSunShadowCrossfade;
uniform float playerSunShadowPenumbra;

float playerSunShadowTap(vec3 uvz, vec2 slope, float bias, vec2 tile, vec2 offset) {
  const vec2 inverseAtlasSize = 1.0 / vec2(${atlasWidth}.0, ${PLAYER_SUN_SHADOW_SIZE}.0);
  // Clamp the bilinear footprint to the initialized depth tile in both axes.
  vec2 pixel = clamp(uvz.xy * tile.y + offset, 0.5, tile.y - 0.5);
  vec2 uv = (pixel + vec2(tile.x, 0.0)) * inverseAtlasSize;
  float referenceDepth = clamp(uvz.z + dot(slope, offset) - bias, 0.0, 1.0);
  return textureLod(playerSunShadowDepth, vec3(uv, referenceDepth), 0.0);
}

float filterPlayerSunShadow(vec3 uvz, vec2 scale, vec2 receiverSlope, vec2 rotation, vec2 tile) {
  vec2 slope = receiverSlope * scale.y;
  // The hardware compares all four bilinear neighbors at one depth. Allow for
  // their half-texel footprint as well as the receiver-plane depth at each tap.
  float bias = 0.12 * scale.y + 0.5 * dot(abs(slope), vec2(1.0));
  float radius = clamp(playerSunShadowPenumbra / scale.x, 0.85, 4.0);
  vec2 axis = rotation * radius;
  mat2 disk = mat2(axis, vec2(-axis.y, axis.x));
  float sum = ${vogelTaps.slice(0, 4).join(' +\n    ')};
  if (sum == 0.0 || sum == 4.0) return sum * 0.25;
  float edgeWeight = smoothstep(0.0, 0.75, min(sum, 4.0 - sum));
  float coarseVisibility = sum * 0.25;
  sum += ${vogelTaps.slice(4).join(' +\n    ')};
  return mix(coarseVisibility, sum / ${pcfTapCount}.0, edgeWeight);
}

float playerSunShadowCoverage(vec3 uvz) {
  vec3 edge = min(uvz, vec3(1.0) - uvz);
  return smoothstep(0.0, ${xyFade}, min(edge.x, edge.y)) * smoothstep(0.0, ${depthFade}, edge.z);
}

float samplePlayerSunShadow(vec3 worldPos, vec3 worldNormal) {
  if (!playerSunShadowEnabled) return 1.0;
  float noL = clamp(dot(worldNormal, playerSunShadowDirection), 0.0, 1.0);
  if (noL <= 0.0) return 1.0;
  vec2 slope = clamp(vec2(dot(worldNormal, playerSunShadowRight), dot(worldNormal, playerSunShadowUp)) / noL, -4.0, 4.0);
  vec3 normalOffset = worldNormal * mix(0.38, 0.08, noL);
  // Keep the rotation stable across frames, including paused/replayed frames.
  float angle = 6.2831853 * fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  vec2 rotation = vec2(cos(angle), sin(angle));
  float nearWeight = 0.0;
  float nearVisibility = 1.0;
  float viewDepth = dot(vec4(worldPos, 1.0), playerSunShadowViewDepth);
  if (playerSunShadowCrossfade.y > 0.0 && viewDepth < playerSunShadowCrossfade.y) {
    vec3 uvz = (playerSunShadowNearMatrix * vec4(worldPos + normalOffset * playerSunShadowNearBiasScale.x, 1.0)).xyz;
    nearWeight = (1.0 - smoothstep(playerSunShadowCrossfade.x, playerSunShadowCrossfade.y, viewDepth))
      * playerSunShadowCoverage(uvz);
    if (nearWeight > 0.0) {
      nearVisibility = filterPlayerSunShadow(uvz, playerSunShadowNearBiasScale, slope, rotation,
        vec2(${PLAYER_SUN_SHADOW_FAR_SIZE}.0, ${PLAYER_SUN_SHADOW_SIZE}.0));
      if (nearWeight >= 1.0) return nearVisibility;
    }
  }
  vec3 uvz = (playerSunShadowMatrix * vec4(worldPos + normalOffset * playerSunShadowBiasScale.x, 1.0)).xyz;
  float coverage = playerSunShadowCoverage(uvz);
  float visibility = 1.0;
  if (coverage > 0.0) {
    visibility = mix(1.0, filterPlayerSunShadow(uvz, playerSunShadowBiasScale, slope, rotation,
      vec2(0.0, ${PLAYER_SUN_SHADOW_FAR_SIZE}.0)), coverage);
  }
  return mix(visibility, nearVisibility, nearWeight);
}
`;

export interface PlayerSunShadowMesh {
  readonly mesh: Mesh;
  /** Supply authored alpha-test depth materials when the color material uses cutouts. */
  readonly depthMaterial?: MeshDepthMaterial | MeshDepthMaterial[];
}

export interface PlayerSunShadowCaster {
  /** Feet origin. Meshes must descend from this root, with a current pose even in POV. */
  readonly root: Object3D;
  readonly meshes: readonly PlayerSunShadowMesh[];
  /** Bounds in world units, including the held weapon pose envelope. */
  readonly radius: number;
  readonly height: number;
  active: boolean;
}

interface ShadowMesh {
  readonly source: Mesh;
  readonly proxy: Mesh;
}

interface ShadowCaster {
  readonly source: PlayerSunShadowCaster;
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

function shadowTarget(width: number, height = width): WebGLRenderTarget {
  const depthTexture = new DepthTexture(width, height, UnsignedIntType);
  depthTexture.minFilter = depthTexture.magFilter = NearestFilter;
  return new WebGLRenderTarget(width, height, {
    format: RedFormat, minFilter: NearestFilter, magFilter: NearestFilter, depthTexture,
  });
}

/** Fallback for drivers that reject a same-format depth blit. */
class ShadowDepthCopy {
  private readonly scene = new Scene();
  private readonly camera = new Camera();
  private readonly quad: Mesh<PlaneGeometry, ShaderMaterial>;

  constructor(depth: DepthTexture, atlasX: number) {
    this.quad = new Mesh(new PlaneGeometry(2, 2), new ShaderMaterial({
      uniforms: { staticDepth: { value: depth }, atlasX: { value: atlasX } },
      vertexShader: 'void main() { gl_Position = vec4(position.xy, 0.0, 1.0); }',
      fragmentShader: `
        uniform highp sampler2D staticDepth;
        uniform int atlasX;
        void main() {
          gl_FragDepth = texelFetch(staticDepth, ivec2(gl_FragCoord.xy) - ivec2(atlasX, 0), 0).r;
          gl_FragColor = vec4(0.0);
        }
      `,
      depthFunc: AlwaysDepth, depthWrite: true, colorWrite: false,
    }));
    this.quad.frustumCulled = false;
    this.scene.add(this.quad);
  }

  render(renderer: WebGLRenderer): void {
    renderer.render(this.scene, this.camera);
  }

  dispose(): void {
    this.quad.geometry.dispose();
    this.quad.material.dispose();
  }
}

class ShadowCascade {
  readonly matrix = { value: new Matrix4() };
  readonly biasScale = { value: new Vector2() };
  readonly camera = new OrthographicCamera();
  readonly cachedReceivers = new Box3();
  staticTarget: WebGLRenderTarget | null = null;
  staticFramebuffer: WebGLFramebuffer | null = null;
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

/**
 * Composite cached map depth and posed actors on two texel-snapped grids.
 * Register on actor/weapon-set changes.
 * Shadow-only meshes share skeletons and geometry and leave the color graph untouched.
 */
export class PlayerSunShadowPass {
  // A single comparison sampler leaves texture units available to map materials.
  private readonly combinedTarget = shadowTarget(atlasWidth, PLAYER_SUN_SHADOW_SIZE);
  private readonly worldCascade = new ShadowCascade(0, PLAYER_SUN_SHADOW_FAR_SIZE);
  private readonly nearCascade = new ShadowCascade(PLAYER_SUN_SHADOW_FAR_SIZE, PLAYER_SUN_SHADOW_SIZE);
  private readonly cascades = [this.worldCascade, this.nearCascade];
  private readonly right = new Vector3();
  private readonly up = new Vector3();
  readonly depthTexture = this.combinedTarget.depthTexture!;
  readonly uniforms = {
    playerSunShadowEnabled: { value: false },
    playerSunShadowDepth: { value: this.depthTexture },
    playerSunShadowMatrix: this.worldCascade.matrix,
    playerSunShadowBiasScale: this.worldCascade.biasScale,
    playerSunShadowNearMatrix: this.nearCascade.matrix,
    playerSunShadowNearBiasScale: this.nearCascade.biasScale,
    playerSunShadowDirection: { value: new Vector3() },
    playerSunShadowRight: { value: this.right },
    playerSunShadowUp: { value: this.up },
    playerSunShadowViewDepth: { value: new Vector4() },
    playerSunShadowCrossfade: { value: new Vector2() },
    playerSunShadowPenumbra: { value: 0 },
  };
  private readonly actorScene = new Scene();
  private readonly staticScene = new Scene();
  private readonly actorMeshes = new Group();
  private world: MapSceneObjects['sunCasters'] | null = null;
  private blitSupported: boolean | undefined;
  private cacheRenderer: WebGLRenderer | null = null;
  private readonly cachedSun = new Vector3();
  private readonly cutPlanes = new Map<Plane, Plane>();
  private readonly depthMaterial = new MeshDepthMaterial({ side: DoubleSide, colorWrite: false });
  private readonly materialCache = new Map<MeshBasicMaterial, MeshDepthMaterial>();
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
    this.combinedTarget.scissorTest = true;
    this.actorScene.add(this.actorMeshes);
    this.setAngularDiameter(0.53);
  }

  setAngularDiameter(degrees: number): void {
    // Convert the angular radius to a world-space footprint at a representative
    // caster distance, then convert to texels independently in each cascade.
    this.uniforms.playerSunShadowPenumbra.value = 150 * Math.tan(degrees * Math.PI / 360);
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
        for (const material of materials) for (const plane of material.clippingPlanes ?? []) {
          if (!this.cutPlanes.has(plane)) this.cutPlanes.set(plane, plane.clone());
        }
      };
      world.root.traverse(registerPlanes);
      world.dynamicRoot.traverse(registerPlanes);
    }
    for (const cascade of this.cascades) cascade.invalidate();
    this.uniforms.playerSunShadowEnabled.value = false;
  }

  setCasters(casters: readonly PlayerSunShadowCaster[]): void {
    this.actorMeshes.clear();
    this.uniforms.playerSunShadowEnabled.value = false;
    const retained = new Set<MeshBasicMaterial>();
    this.casters = casters.map((source) => ({
      source,
      meshes: source.meshes.map(({ mesh, depthMaterial }) => {
        const fromColor = (material: Material): MeshDepthMaterial => {
          if (!(material instanceof MeshBasicMaterial) || (material.alphaTest === 0 && !material.transparent)) return this.depthMaterial;
          retained.add(material);
          let depth = this.materialCache.get(material);
          if (depth === undefined) {
            depth = new MeshDepthMaterial({ map: material.map, alphaTest: material.alphaTest, side: DoubleSide, colorWrite: false });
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
    for (const [material, depth] of this.materialCache) if (!retained.has(material)) {
      depth.dispose();
      this.materialCache.delete(material);
    }
  }

  /** sunDirection points from a receiver towards the sun, in Three world space. */
  render(renderer: WebGLRenderer, camera: PerspectiveCamera, sunDirection: Vector3, povRoot: Object3D | null = null): boolean {
    if (this.cacheRenderer !== renderer) {
      // Initialize both atlas regions before a draw that skips sun sampling.
      renderer.initRenderTarget(this.combinedTarget);
      for (const cascade of this.cascades) {
        cascade.staticFramebuffer = null;
        cascade.invalidate();
      }
      this.cacheRenderer = renderer;
      this.blitSupported = undefined;
    }
    const { playerSunShadowEnabled: enabled, playerSunShadowDirection: { value: sun } } = this.uniforms;
    enabled.value = false;
    const lengthSq = sunDirection.lengthSq();
    if (!Number.isFinite(lengthSq) || lengthSq < 1e-8 || (this.world === null && !this.casters.some(({ source }) => source.active))) return false;
    sun.copy(sunDirection).multiplyScalar(1 / Math.sqrt(lengthSq));
    if (Math.abs(sun.y) > 0.99) this.right.set(1, 0, 0);
    else this.right.set(0, 1, 0);
    this.right.cross(sun).normalize();
    this.up.crossVectors(sun, this.right);
    this.lightBasis.makeBasis(this.right, this.up, sun);
    camera.updateWorldMatrix(true, false);
    this.receiverFrustum.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    const view = camera.matrixWorldInverse.elements;
    this.uniforms.playerSunShadowViewDepth.value.set(-view[2]!, -view[6]!, -view[10]!, -view[14]!);
    const split = this.world === null ? 0 : Math.min(nearReceiverDistance, camera.far);
    this.uniforms.playerSunShadowCrossfade.value.set(Math.max(0, split - cascadeCrossfade), split);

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
    const autoClear = renderer.autoClear;
    const xr = renderer.xr.enabled;
    renderer.xr.enabled = false;
    renderer.autoClear = false;
    try {
      this.fitReceiverBounds(camera, receiverDistance);
      const hasWorldDepth = this.renderCascade(renderer, this.worldCascade, sun, povRoot);
      if (split > 0) {
        this.fitReceiverBounds(camera, split);
        this.renderCascade(renderer, this.nearCascade, sun, povRoot);
      }
      enabled.value = hasWorldDepth;
      return hasWorldDepth;
    } finally {
      if (renderer.getRenderTarget() !== previousTarget) renderer.setRenderTarget(previousTarget, previousFace, previousMip);
      renderer.autoClear = autoClear;
      renderer.xr.enabled = xr;
    }
  }

  private renderCascade(
    renderer: WebGLRenderer, cascade: ShadowCascade, sun: Vector3, povRoot: Object3D | null,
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
          return plane.distanceToPoint(this.point) + support + Math.max(0, -normal.dot(sun) * shadowReach) >= 0;
        });
        this.toLightSpace(this.point);
      }
      const dx = Math.hypot(this.right.x, this.right.z) * radius + Math.abs(this.right.y) * height * 0.5;
      const dy = Math.hypot(this.up.x, this.up.z) * radius + Math.abs(this.up.y) * height * 0.5;
      const dz = Math.hypot(sun.x, sun.z) * radius + Math.abs(sun.y) * height * 0.5;
      const { x, y, z } = this.point;
      eligible &&= x + dx >= this.receiverMin.x && x - dx <= this.receiverMax.x
        && y + dy >= this.receiverMin.y && y - dy <= this.receiverMax.y
        && z + dz >= this.receiverMin.z && z - dz - shadowReach <= this.receiverMax.z;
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
    if (world === null) {
      this.fitShadowCamera(cascade, false);
      this.bindCascade(renderer, cascade);
      renderer.clear(false, true, false);
    } else {
      const redrawStatic = !cascade.staticValid || !cascade.cachedReceivers.containsPoint(this.receiverMin)
        || !cascade.cachedReceivers.containsPoint(this.receiverMax);
      if (!redrawStatic && !hasMovingDepth && cascade.combinedIsStatic) return true;

      const staticTarget = cascade.staticTarget ??= shadowTarget(cascade.size);
      if (redrawStatic) {
        cascade.invalidate();
        this.fitShadowCamera(cascade, true);
        world.setView(cascade.camera);
        renderer.setRenderTarget(staticTarget);
        renderer.clear(false, true, false);
        renderer.render(this.staticScene, cascade.camera);
        const gl = renderer.getContext() as WebGL2RenderingContext;
        if (cascade.staticFramebuffer === null && typeof gl.blitFramebuffer === 'function') {
          cascade.staticFramebuffer = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING) as WebGLFramebuffer;
        }
        cascade.staticValid = true;
      }
      cascade.combinedIsStatic = false;
      this.copyStaticDepth(renderer, cascade, staticTarget.depthTexture!);
      cascade.combinedIsStatic = !hasMovingDepth;
    }
    if (hasMovingDepth) renderer.render(this.actorScene, cascade.camera);
    return true;
  }

  private bindCascade(renderer: WebGLRenderer, cascade: ShadowCascade): void {
    const { combinedTarget: target } = this;
    target.viewport.set(cascade.atlasX, 0, cascade.size, cascade.size);
    target.scissor.copy(target.viewport);
    renderer.setRenderTarget(target);
  }

  private copyStaticDepth(renderer: WebGLRenderer, cascade: ShadowCascade, depth: DepthTexture): void {
    this.bindCascade(renderer, cascade);
    if (cascade.staticFramebuffer !== null && this.blitSupported !== false) {
      const gl = renderer.getContext() as WebGL2RenderingContext;
      const size = cascade.size;
      renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, cascade.staticFramebuffer);
      try {
        gl.blitFramebuffer(0, 0, size, size, cascade.atlasX, 0, cascade.atlasX + size, size, gl.DEPTH_BUFFER_BIT, gl.NEAREST);
        // Probe this format pair once. Avoid synchronizing with the GPU on cache hits.
        this.blitSupported ??= gl.getError() === gl.NO_ERROR;
      } finally {
        renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      }
      if (this.blitSupported) return;
    }
    (cascade.depthCopy ??= new ShadowDepthCopy(depth, cascade.atlasX)).render(renderer);
  }

  private toLightSpace(point: Vector3): void {
    point.set(point.dot(this.right), point.dot(this.up), point.dot(this.uniforms.playerSunShadowDirection.value));
  }

  private fitReceiverBounds(camera: PerspectiveCamera, distance: number): void {
    this.receiverMin.setScalar(Infinity);
    this.receiverMax.setScalar(-Infinity);
    const far = Math.min(camera.far, Math.max(distance, camera.near));
    for (let y = -1; y <= 1; y += 2) for (let x = -1; x <= 1; x += 2) {
      this.cornerRay.set(x, y, 0).applyMatrix4(camera.projectionMatrixInverse);
      for (let plane = 0; plane < 2; plane++) {
        const distance = plane === 0 ? camera.near : far;
        this.viewPoint.copy(this.cornerRay).multiplyScalar(-distance / this.cornerRay.z).applyMatrix4(camera.matrixWorld);
        this.toLightSpace(this.viewPoint);
        this.receiverMin.min(this.viewPoint);
        this.receiverMax.max(this.viewPoint);
      }
    }
  }

  private fitShadowCamera(cascade: ShadowCascade, withWorld: boolean): void {
    const { camera } = cascade;
    const min = withWorld ? this.receiverMin : this.casterMin;
    const max = withWorld ? this.receiverMax : this.casterMax;
    const span = Math.max(max.x - min.x, max.y - min.y);
    const extent = Math.ceil((span * (withWorld ? 1 + 2 * cacheMargin : 1) + 2 * padding) / extentStep) * extentStep;
    const texel = extent / cascade.size;
    const x = Math.round((min.x + max.x) * 0.5 / texel) * texel;
    const y = Math.round((min.y + max.y) * 0.5 / texel) * texel;
    const depthMargin = padding + (withWorld ? (max.z - min.z + shadowReach) * cacheMargin : 0);
    const z = max.z + depthMargin + (withWorld ? shadowReach : 0);
    const receiverDepth = withWorld ? min.z : Math.min(min.z, Math.max(this.receiverMin.z, min.z - shadowReach));
    camera.left = camera.bottom = -extent * 0.5;
    camera.right = camera.top = extent * 0.5;
    camera.near = 1;
    camera.far = z - receiverDepth + depthMargin;
    camera.position.set(x, y, z).applyMatrix4(this.lightBasis);
    camera.quaternion.setFromRotationMatrix(this.lightBasis);
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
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
