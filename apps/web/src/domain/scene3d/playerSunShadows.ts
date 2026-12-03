import {
  AttachedBindMode, DepthTexture, DoubleSide, Matrix4, Mesh, MeshDepthMaterial, NearestFilter,
  OrthographicCamera, RedFormat, Scene, SkinnedMesh, UnsignedIntType, Vector2, Vector3,
  WebGLRenderTarget, type Object3D, type PerspectiveCamera, type WebGLRenderer,
} from 'three';

export const PLAYER_SUN_SHADOW_SIZE = 1024;
const receiverDistance = 1800;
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
uniform highp sampler2D playerSunShadowDepth;
uniform mat4 playerSunShadowMatrix;
uniform vec2 playerSunShadowBiasScale;
uniform vec3 playerSunShadowDirection;
`;

/** Complete receiver snippet, including the declarations. */
export const PLAYER_SUN_SHADOW_GLSL = PLAYER_SUN_SHADOW_UNIFORMS + `
const vec2 playerSunShadowPoisson[9] = vec2[9](
  vec2(0.0, 0.0), vec2(-0.79, -0.61), vec2(0.35, -0.91),
  vec2(0.94, -0.29), vec2(0.63, 0.76), vec2(-0.41, 0.92),
  vec2(-0.96, 0.27), vec2(0.31, 0.40), vec2(-0.20, -0.39)
);

float samplePlayerSunShadow(vec3 worldPos, vec3 worldNormal) {
  if (!playerSunShadowEnabled) return 1.0;
  float slope = 1.0 - clamp(dot(worldNormal, playerSunShadowDirection), 0.0, 1.0);
  vec3 biased = worldPos + worldNormal * playerSunShadowBiasScale.x * (0.35 + 0.85 * slope);
  vec3 uvz = (playerSunShadowMatrix * vec4(biased, 1.0)).xyz;
  vec3 edge = min(uvz, vec3(1.0) - uvz);
  if (min(edge.x, min(edge.y, edge.z)) <= 0.0) return 1.0;
  float visible = 0.0;
  float referenceDepth = uvz.z - playerSunShadowBiasScale.y * (0.20 + 0.35 * slope);
  const mat2 rotatePoisson = mat2(0.92388, 0.38268, -0.38268, 0.92388);
  for (int i = 0; i < 9; ++i) {
    vec2 uv = uvz.xy + rotatePoisson * playerSunShadowPoisson[i] * (1.85 / ${PLAYER_SUN_SHADOW_SIZE}.0);
    visible += step(referenceDepth, texture(playerSunShadowDepth, uv).r);
  }
  float coverage = smoothstep(0.0, 0.035, min(edge.x, edge.y)) * smoothstep(0.0, 0.02, edge.z);
  return mix(1.0, visible / 9.0, coverage);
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
  private readonly camera = new OrthographicCamera();
  private readonly depthMaterial = new MeshDepthMaterial({ side: DoubleSide, colorWrite: false });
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
  private casters: readonly ShadowCaster[] = [];

  setCasters(casters: readonly PlayerSunShadowCaster[]): void {
    this.scene.clear();
    this.uniforms.playerSunShadowEnabled.value = false;
    this.casters = casters.map((source) => ({
      source,
      meshes: source.meshes.map(({ mesh, depthMaterial }) => {
        const material = depthMaterial ?? this.depthMaterial;
        const proxy = mesh instanceof SkinnedMesh
          ? new SkinnedMesh(mesh.geometry, material)
          : new Mesh(mesh.geometry, material);
        proxy.matrixAutoUpdate = false;
        proxy.matrixWorldAutoUpdate = false;
        // Bounds of a registered actor include all poses. Static geometry bounds do not.
        proxy.frustumCulled = false;
        this.scene.add(proxy);
        return { source: mesh, proxy };
      }),
    }));
  }

  /** sunDirection points from a receiver towards the sun, in Three world space. */
  render(renderer: WebGLRenderer, camera: PerspectiveCamera, sunDirection: Vector3, povRoot: Object3D | null = null): boolean {
    const { playerSunShadowEnabled: enabled, playerSunShadowDirection: { value: sun } } = this.uniforms;
    enabled.value = false;
    const lengthSq = sunDirection.lengthSq();
    if (!Number.isFinite(lengthSq) || lengthSq < 1e-8 || this.casters.length === 0) return false;
    sun.copy(sunDirection).multiplyScalar(1 / Math.sqrt(lengthSq));
    if (Math.abs(sun.y) > 0.99) this.right.set(1, 0, 0);
    else this.right.set(0, 1, 0);
    this.right.cross(sun).normalize();
    this.up.crossVectors(sun, this.right);
    this.lightBasis.makeBasis(this.right, this.up, sun);
    this.fitReceiverBounds(camera);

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
    if (!hasCaster) return false;
    this.fitShadowCamera();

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
    const { casterMin: min, casterMax: max, camera } = this;
    const extent = Math.ceil((Math.max(max.x - min.x, max.y - min.y) + 2 * padding) / extentStep) * extentStep;
    const texel = extent / PLAYER_SUN_SHADOW_SIZE;
    const x = Math.round((min.x + max.x) * 0.5 / texel) * texel;
    const y = Math.round((min.y + max.y) * 0.5 / texel) * texel;
    const z = max.z + padding;
    const receiverDepth = Math.min(min.z, Math.max(this.receiverMin.z, min.z - shadowReach));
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
    this.setCasters([]);
    this.target.dispose();
    this.depthMaterial.dispose();
  }
}
