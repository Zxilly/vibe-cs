import {
  AlwaysDepth, AttachedBindMode, Box3, Camera, DepthTexture, DoubleSide, Frustum, Group, LessEqualCompare, LinearFilter, Matrix4, Mesh,
  MeshBasicMaterial, MeshDepthMaterial, NearestFilter, OrthographicCamera, PlaneGeometry, RedFormat, Scene, ShaderMaterial,
  SkinnedMesh, UnsignedIntType, Vector2, Vector3, WebGLRenderTarget,
  type Material, type Object3D, type PerspectiveCamera, type Plane, type WebGLRenderer,
} from 'three';
import type { MapSceneObjects } from './mapSceneObjects';

export const PLAYER_SUN_SHADOW_SIZE = 2048;
const receiverDistance = 700;
const shadowReach = 650;
const padding = 8;
const extentStep = 32;
const cacheMargin = 0.125;
const xyFade = 0.035;
const depthFade = 0.02;

const clipToTexture = new Matrix4().set(
  0.5, 0, 0, 0.5,
  0, 0.5, 0, 0.5,
  0, 0, 0.5, 0.5,
  0, 0, 0, 1,
);

/** GLSL declarations. Bind PlayerSunShadowPass.uniforms to the receiver material. */
export const PLAYER_SUN_SHADOW_UNIFORMS = `
uniform bool playerSunShadowEnabled;
uniform highp sampler2DShadow playerSunShadowDepth;
uniform mat4 playerSunShadowMatrix;
uniform vec2 playerSunShadowBiasScale;
uniform vec3 playerSunShadowDirection;
uniform vec3 playerSunShadowRight;
uniform vec3 playerSunShadowUp;
uniform float playerSunShadowPenumbra;
`;

/** Complete receiver snippet, including the declarations. */
export const PLAYER_SUN_SHADOW_GLSL = PLAYER_SUN_SHADOW_UNIFORMS + `
float playerSunShadowTap(vec2 pixel, vec3 projected, vec2 gradient, float bias) {
  vec2 uv = (pixel + 0.5) / ${PLAYER_SUN_SHADOW_SIZE}.0;
  float depth = projected.z + dot(gradient, uv - projected.xy) - bias;
  return textureLod(playerSunShadowDepth, vec3(uv, depth), 0.0);
}
float playerSunShadowRow(vec4 columns, float row, vec4 weights, vec3 projected, vec2 gradient, float bias) {
  return dot(weights, vec4(
    playerSunShadowTap(vec2(columns.x, row), projected, gradient, bias),
    playerSunShadowTap(vec2(columns.y, row), projected, gradient, bias),
    playerSunShadowTap(vec2(columns.z, row), projected, gradient, bias),
    playerSunShadowTap(vec2(columns.w, row), projected, gradient, bias)
  ));
}
float samplePlayerSunShadow(vec3 worldPos, vec3 worldNormal) {
  if (!playerSunShadowEnabled) return 1.0;
  float noL = clamp(dot(worldNormal, playerSunShadowDirection), 0.0, 1.0);
  if (noL <= 0.0) return 1.0;
  vec3 biased = worldPos + worldNormal * playerSunShadowBiasScale.x * mix(0.25, 0.08, noL);
  vec3 uvz = (playerSunShadowMatrix * vec4(biased, 1.0)).xyz;
  vec3 edge = min(uvz, vec3(1.0) - uvz);
  if (min(edge.x, min(edge.y, edge.z)) <= 0.0) return 1.0;
  // Compare at each texel's depth on the geometric receiver plane. A single
  // reference depth for the entire filter shadows sloped, sun-facing floors.
  vec2 slope = vec2(dot(worldNormal, playerSunShadowRight), dot(worldNormal, playerSunShadowUp));
  vec2 gradient = clamp(slope / noL, -4.0, 4.0) * (${PLAYER_SUN_SHADOW_SIZE}.0 * playerSunShadowBiasScale.y);
  float bias = playerSunShadowBiasScale.y * mix(0.35, 0.12, noL);
  vec2 coordinate = uvz.xy * ${PLAYER_SUN_SHADOW_SIZE}.0 - 0.5;
  vec2 pixel = floor(coordinate);
  vec2 weight = fract(coordinate);
  float visible;
  if (playerSunShadowPenumbra > 1.0) {
    // A wider footprint still compares at texel centers. Filtering between
    // centers would compare both texels at the same depth on a sloped surface.
    vec4 offsets = vec4(-1, 0, 1, 2) * ceil(playerSunShadowPenumbra * 0.5);
    vec4 columns = pixel.x + offsets;
    vec4 rows = pixel.y + offsets;
    vec4 x = max(vec4(1.0) - abs(columns - coordinate.x) / playerSunShadowPenumbra, vec4(0.0));
    vec4 y = max(vec4(1.0) - abs(rows - coordinate.y) / playerSunShadowPenumbra, vec4(0.0));
    x /= dot(x, vec4(1.0));
    y /= dot(y, vec4(1.0));
    visible = dot(y, vec4(
      playerSunShadowRow(columns, rows.x, x, uvz, gradient, bias),
      playerSunShadowRow(columns, rows.y, x, uvz, gradient, bias),
      playerSunShadowRow(columns, rows.z, x, uvz, gradient, bias),
      playerSunShadowRow(columns, rows.w, x, uvz, gradient, bias)
    ));
  } else if (abs(gradient.x) < 1e-6) {
    // At constant depth along a row, the comparison sampler provides X filtering.
    vec2 row = vec2(coordinate.x, pixel.y);
    float low = playerSunShadowTap(row, uvz, gradient, bias);
    float high = playerSunShadowTap(row + vec2(0, 1), uvz, gradient, bias);
    visible = mix(low, high, weight.y);
  } else {
    float a = playerSunShadowTap(pixel, uvz, gradient, bias);
    float b = playerSunShadowTap(pixel + vec2(1, 0), uvz, gradient, bias);
    float c = playerSunShadowTap(pixel + vec2(0, 1), uvz, gradient, bias);
    float d = playerSunShadowTap(pixel + vec2(1, 1), uvz, gradient, bias);
    visible = mix(mix(a, b, weight.x), mix(c, d, weight.x), weight.y);
  }
  float coverage = smoothstep(0.0, ${xyFade}, min(edge.x, edge.y)) * smoothstep(0.0, ${depthFade}, edge.z);
  return mix(1.0, visible, coverage);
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

function shadowTarget(): WebGLRenderTarget {
  const depthTexture = new DepthTexture(PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE, UnsignedIntType);
  depthTexture.minFilter = depthTexture.magFilter = NearestFilter;
  return new WebGLRenderTarget(PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE, {
    format: RedFormat, minFilter: NearestFilter, magFilter: NearestFilter, depthTexture,
  });
}

/** Fallback for drivers that reject a same-format depth blit. */
class ShadowDepthCopy {
  private readonly scene = new Scene();
  private readonly camera = new Camera();
  private readonly quad: Mesh<PlaneGeometry, ShaderMaterial>;

  constructor(depth: DepthTexture) {
    this.quad = new Mesh(new PlaneGeometry(2, 2), new ShaderMaterial({
      uniforms: { staticDepth: { value: depth } },
      vertexShader: 'void main() { gl_Position = vec4(position.xy, 0.0, 1.0); }',
      fragmentShader: `
        uniform highp sampler2D staticDepth;
        void main() {
          gl_FragDepth = texelFetch(staticDepth, ivec2(gl_FragCoord.xy), 0).r;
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

/**
 * Composite cached map depth and posed actors on the same 2048² texel grid.
 * Register on actor/weapon-set changes.
 * Shadow-only meshes share skeletons and geometry and leave the color graph untouched.
 */
export class PlayerSunShadowPass {
  private readonly combinedTarget = shadowTarget();
  readonly depthTexture = this.combinedTarget.depthTexture!;
  readonly uniforms = {
    playerSunShadowEnabled: { value: false },
    playerSunShadowDepth: { value: this.depthTexture },
    playerSunShadowMatrix: { value: new Matrix4() },
    playerSunShadowBiasScale: { value: new Vector2() },
    playerSunShadowDirection: { value: new Vector3() },
    playerSunShadowRight: { value: new Vector3() },
    playerSunShadowUp: { value: new Vector3() },
    playerSunShadowPenumbra: { value: 1 },
  };
  private readonly actorScene = new Scene();
  private readonly staticScene = new Scene();
  private readonly actorMeshes = new Group();
  private world: MapSceneObjects['sunCasters'] | null = null;
  private staticTarget: WebGLRenderTarget | null = null;
  private staticFramebuffer: WebGLFramebuffer | null = null;
  private depthCopy: ShadowDepthCopy | null = null;
  private blitSupported: boolean | undefined;
  private cacheRenderer: WebGLRenderer | null = null;
  private readonly cachedSun = new Vector3();
  private readonly cachedReceivers = new Box3();
  private staticValid = false;
  private combinedIsStatic = false;
  private readonly cutPlanes = new Map<Plane, Plane>();
  private readonly camera = new OrthographicCamera();
  private readonly depthMaterial = new MeshDepthMaterial({ side: DoubleSide, colorWrite: false });
  private readonly materialCache = new Map<MeshBasicMaterial, MeshDepthMaterial>();
  private readonly right = new Vector3();
  private readonly up = new Vector3();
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
    this.actorScene.add(this.actorMeshes);
  }

  setAngularDiameter(degrees: number): void {
    this.uniforms.playerSunShadowPenumbra.value = Math.tan(degrees * Math.PI / 360) / Math.tan(0.53 * Math.PI / 360);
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
    this.staticValid = this.combinedIsStatic = false;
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
      // WebGL validates active shadow samplers even when the shader skips sampling.
      renderer.initRenderTarget(this.combinedTarget);
      this.cacheRenderer = renderer;
      this.staticFramebuffer = null;
      this.blitSupported = undefined;
      this.staticValid = this.combinedIsStatic = false;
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
    this.fitReceiverBounds(camera);
    this.receiverFrustum.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));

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
    if (this.world === null && !hasCaster) return false;
    const world = this.world;
    const hasMovingDepth = hasCaster || (world?.dynamicRoot.children.some((prop) => prop.visible) ?? false);
    if (world === null) this.fitShadowCamera(false);
    const redrawStatic = world !== null && !this.canReuseStatic(sun);
    if (world !== null && !redrawStatic && !hasMovingDepth && this.combinedIsStatic) {
      enabled.value = true;
      return true;
    }

    const previousTarget = renderer.getRenderTarget();
    const previousFace = renderer.getActiveCubeFace();
    const previousMip = renderer.getActiveMipmapLevel();
    const autoClear = renderer.autoClear;
    const xr = renderer.xr.enabled;
    renderer.xr.enabled = false;
    renderer.autoClear = false;
    try {
      if (world === null) {
        renderer.setRenderTarget(this.combinedTarget);
        renderer.clear(false, true, false);
      } else {
        const staticTarget = this.staticTarget ??= shadowTarget();
        if (redrawStatic) {
          this.staticValid = this.combinedIsStatic = false;
          this.fitShadowCamera(true);
          world.setView(this.camera);
          renderer.setRenderTarget(staticTarget);
          renderer.clear(false, true, false);
          renderer.render(this.staticScene, this.camera);
          const gl = renderer.getContext() as WebGL2RenderingContext;
          if (this.staticFramebuffer === null && typeof gl.blitFramebuffer === 'function') {
            this.staticFramebuffer = gl.getParameter(gl.DRAW_FRAMEBUFFER_BINDING) as WebGLFramebuffer;
          }
          this.cachedSun.copy(sun);
          for (const [plane, cached] of this.cutPlanes) cached.copy(plane);
          this.staticValid = true;
        }
        this.combinedIsStatic = false;
        this.copyStaticDepth(renderer, staticTarget.depthTexture!);
        this.combinedIsStatic = !hasMovingDepth;
      }
      if (hasMovingDepth) renderer.render(this.actorScene, this.camera);
    } finally {
      renderer.setRenderTarget(previousTarget, previousFace, previousMip);
      renderer.autoClear = autoClear;
      renderer.xr.enabled = xr;
    }
    enabled.value = true;
    return true;
  }

  private canReuseStatic(sun: Vector3): boolean {
    if (!this.staticValid || !this.cachedSun.equals(sun)
      || !this.cachedReceivers.containsPoint(this.receiverMin) || !this.cachedReceivers.containsPoint(this.receiverMax)) return false;
    for (const [plane, cached] of this.cutPlanes) if (!cached.equals(plane)) return false;
    return true;
  }

  private copyStaticDepth(renderer: WebGLRenderer, depth: DepthTexture): void {
    // Initialize the destination attachment and apply its full-size viewport/scissor.
    renderer.setRenderTarget(this.combinedTarget);
    if (this.staticFramebuffer === null) return;
    if (this.blitSupported !== false) {
      const gl = renderer.getContext() as WebGL2RenderingContext;
      const size = PLAYER_SUN_SHADOW_SIZE;
      renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, this.staticFramebuffer);
      try {
        gl.blitFramebuffer(0, 0, size, size, 0, 0, size, size, gl.DEPTH_BUFFER_BIT, gl.NEAREST);
        // Probe this format pair once. Avoid synchronizing with the GPU on cache hits.
        this.blitSupported ??= gl.getError() === gl.NO_ERROR;
      } finally {
        renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      }
      if (this.blitSupported) return;
    }
    (this.depthCopy ??= new ShadowDepthCopy(depth)).render(renderer);
  }

  private toLightSpace(point: Vector3): void {
    point.set(point.dot(this.right), point.dot(this.up), point.dot(this.uniforms.playerSunShadowDirection.value));
  }

  private fitReceiverBounds(camera: PerspectiveCamera): void {
    camera.updateWorldMatrix(true, false);
    this.receiverMin.setScalar(Infinity);
    this.receiverMax.setScalar(-Infinity);
    const far = Math.min(camera.far, Math.max(receiverDistance, camera.near));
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

  private fitShadowCamera(withWorld: boolean): void {
    const { camera } = this;
    const min = withWorld ? this.receiverMin : this.casterMin;
    const max = withWorld ? this.receiverMax : this.casterMax;
    const span = Math.max(max.x - min.x, max.y - min.y);
    const extent = Math.ceil((span * (withWorld ? 1 + 2 * cacheMargin : 1) + 2 * padding) / extentStep) * extentStep;
    const texel = extent / PLAYER_SUN_SHADOW_SIZE;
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
    const shadowMatrix = this.uniforms.playerSunShadowMatrix.value;
    shadowMatrix.copy(clipToTexture).multiply(camera.projectionMatrix).multiply(camera.matrixWorldInverse);
    const m = shadowMatrix.elements;
    this.uniforms.playerSunShadowRight.value.set(m[0]!, m[4]!, m[8]!).normalize();
    this.uniforms.playerSunShadowUp.value.set(m[1]!, m[5]!, m[9]!).normalize();
    this.uniforms.playerSunShadowBiasScale.value.set(texel, texel / (camera.far - camera.near));
    if (withWorld) {
      // Keep active receivers clear of the fade and retain the full upstream caster reach.
      const interior = extent * (0.5 - xyFade) - texel;
      const depthInset = (camera.far - camera.near) * depthFade + texel;
      this.cachedReceivers.min.set(x - interior, y - interior, z - camera.far + depthInset);
      this.cachedReceivers.max.set(x + interior, y + interior, z - camera.near - Math.max(shadowReach, depthInset));
    }
  }

  dispose(): void {
    this.setWorld(null);
    this.setCasters([]);
    this.cacheRenderer = null;
    this.staticFramebuffer = null;
    this.depthCopy?.dispose();
    this.staticTarget?.dispose();
    this.combinedTarget.dispose();
    this.depthMaterial.dispose();
  }
}
