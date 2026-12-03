import {
  AttachedBindMode, DepthTexture, DoubleSide, Frustum, Group, LessEqualCompare, Matrix4, Mesh, MeshBasicMaterial, MeshDepthMaterial, NearestFilter,
  OrthographicCamera, RedFormat, Scene, SkinnedMesh, UnsignedIntType, Vector2, Vector3, type Material,
  WebGLRenderTarget, type Object3D, type PerspectiveCamera, type WebGLRenderer,
} from 'three';
import type { MapSceneObjects } from './mapSceneObjects';

export const PLAYER_SUN_SHADOW_SIZE = 2048;
const receiverDistance = 700;
const shadowReach = 650;
const padding = 8;
const extentStep = 32;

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
`;

/** Complete receiver snippet, including the declarations. */
export const PLAYER_SUN_SHADOW_GLSL = PLAYER_SUN_SHADOW_UNIFORMS + `
float playerSunShadowTap(vec2 pixel, vec3 projected, vec2 gradient, float bias) {
  vec2 uv = (pixel + 0.5) / ${PLAYER_SUN_SHADOW_SIZE}.0;
  float depth = projected.z + dot(gradient, uv - projected.xy) - bias;
  return textureLod(playerSunShadowDepth, vec3(uv, depth), 0.0);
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
  mat4 rows = transpose(playerSunShadowMatrix);
  vec2 slope = vec2(dot(worldNormal, normalize(rows[0].xyz)), dot(worldNormal, normalize(rows[1].xyz)));
  vec2 gradient = clamp(slope / noL, -4.0, 4.0) * (${PLAYER_SUN_SHADOW_SIZE}.0 * playerSunShadowBiasScale.y);
  float bias = playerSunShadowBiasScale.y * mix(0.35, 0.12, noL);
  vec2 coordinate = uvz.xy * ${PLAYER_SUN_SHADOW_SIZE}.0 - 0.5;
  vec2 pixel = floor(coordinate);
  vec2 weight = fract(coordinate);
  float a = playerSunShadowTap(pixel, uvz, gradient, bias);
  float b = playerSunShadowTap(pixel + vec2(1, 0), uvz, gradient, bias);
  float c = playerSunShadowTap(pixel + vec2(0, 1), uvz, gradient, bias);
  float d = playerSunShadowTap(pixel + vec2(1, 1), uvz, gradient, bias);
  float visible = mix(mix(a, b, weight.x), mix(c, d, weight.x), weight.y);
  float coverage = smoothstep(0.0, 0.035, min(edge.x, edge.y)) * smoothstep(0.0, 0.02, edge.z);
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

/**
 * Render posed geometry into one depth target. Register on actor/weapon-set changes.
 * Shadow-only meshes share skeletons and geometry and leave the color graph untouched.
 */
export class PlayerSunShadowPass {
  readonly depthTexture = new DepthTexture(PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE, UnsignedIntType);
  private readonly target = new WebGLRenderTarget(PLAYER_SUN_SHADOW_SIZE, PLAYER_SUN_SHADOW_SIZE, {
    format: RedFormat, minFilter: NearestFilter, magFilter: NearestFilter, depthTexture: this.depthTexture,
  });
  readonly uniforms = {
    playerSunShadowEnabled: { value: false },
    playerSunShadowDepth: { value: this.depthTexture },
    playerSunShadowMatrix: { value: new Matrix4() },
    playerSunShadowBiasScale: { value: new Vector2() },
    playerSunShadowDirection: { value: new Vector3() },
  };
  private readonly scene = new Scene();
  private readonly actorMeshes = new Group();
  private world: MapSceneObjects['sunCasters'] | null = null;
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
    this.depthTexture.minFilter = this.depthTexture.magFilter = NearestFilter;
    this.scene.add(this.actorMeshes);
  }

  setWorld(world: MapSceneObjects['sunCasters'] | null): void {
    this.world?.root.removeFromParent();
    this.world = world;
    if (world !== null) this.scene.add(world.root);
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
    this.fitShadowCamera();
    this.world?.setView(this.camera);

    const previousTarget = renderer.getRenderTarget();
    const previousFace = renderer.getActiveCubeFace();
    const previousMip = renderer.getActiveMipmapLevel();
    const autoClear = renderer.autoClear;
    const xr = renderer.xr.enabled;
    renderer.xr.enabled = false;
    renderer.autoClear = false;
    try {
      renderer.setRenderTarget(this.target);
      renderer.clear(false, true, false);
      renderer.render(this.scene, this.camera);
    } finally {
      renderer.setRenderTarget(previousTarget, previousFace, previousMip);
      renderer.autoClear = autoClear;
      renderer.xr.enabled = xr;
    }
    enabled.value = true;
    return true;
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

  private fitShadowCamera(): void {
    const { camera } = this;
    const min = this.world === null ? this.casterMin : this.receiverMin;
    const max = this.world === null ? this.casterMax : this.receiverMax;
    const extent = Math.ceil((Math.max(max.x - min.x, max.y - min.y) + 2 * padding) / extentStep) * extentStep;
    const texel = extent / PLAYER_SUN_SHADOW_SIZE;
    const x = Math.round((min.x + max.x) * 0.5 / texel) * texel;
    const y = Math.round((min.y + max.y) * 0.5 / texel) * texel;
    const z = max.z + padding + (this.world === null ? 0 : shadowReach);
    const receiverDepth = this.world === null ? Math.min(min.z, Math.max(this.receiverMin.z, min.z - shadowReach)) : min.z;
    camera.left = camera.bottom = -extent * 0.5;
    camera.right = camera.top = extent * 0.5;
    camera.near = 1;
    camera.far = z - receiverDepth + padding;
    camera.position.set(x, y, z).applyMatrix4(this.lightBasis);
    camera.quaternion.setFromRotationMatrix(this.lightBasis);
    camera.updateProjectionMatrix();
    camera.updateMatrixWorld();
    this.uniforms.playerSunShadowMatrix.value.copy(clipToTexture).multiply(camera.projectionMatrix).multiply(camera.matrixWorldInverse);
    this.uniforms.playerSunShadowBiasScale.value.set(texel, texel / (camera.far - camera.near));
  }

  dispose(): void {
    this.setWorld(null);
    this.setCasters([]);
    this.target.dispose();
    this.depthMaterial.dispose();
  }
}
