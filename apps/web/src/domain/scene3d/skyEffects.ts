import {
  AdditiveBlending, BufferAttribute, BufferGeometry, ClampToEdgeWrapping, Color, DataTexture, DoubleSide,
  Float32BufferAttribute, FrontSide, Frustum, GLSL3, Group, Matrix4, Mesh, MirroredRepeatWrapping, NormalBlending,
  RepeatWrapping, ShaderMaterial, SRGBColorSpace, Vector4,
  type DepthTexture, type IUniform, type PerspectiveCamera, type Texture,
} from 'three';

import type { AssetTexture } from '../../data/assetContainer';
import { MAP_FOG_GLSL } from './mapSceneShaders';
import { createTexture } from './mapSceneTextures';
import { sourcePoint, type Point3 } from './sceneMath';

/** sky_vulkan_50_ps 0-0. The input has already been rotated by the sky entity. */
export const SKY_BACKDROP_GLSL = `
uniform vec3 skyBackdrop; // material rotation in turns, horizon offset, render-only gain
vec3 mapBackdropRadiance(vec3 direction) {
  vec3 ray = normalize(mapSkyDirection(direction));
  float angle = skyBackdrop.x * 6.2831854820251465;
  float s = sin(angle), c = cos(angle);
  vec3 lookup = normalize(vec3(c * ray.x - s * ray.y, s * ray.x + c * ray.y, ray.z + skyBackdrop.y));
  return max(textureCube(skyCube, lookup).rgb * skyIntensity * skyBackdrop.z, vec3(0.0));
}
`;

type Point2 = readonly [number, number];
type Address = 'repeat' | 'mirror' | 'clamp';
type Fade = { readonly min: number; readonly max: number; readonly falloff: number };
type Mask = { readonly texture: string | null; readonly panSpeed: Point2; readonly scale: Point2 };

export interface SkyEffectLayer {
  readonly material: string;
  readonly positions: readonly Point3[];
  readonly normals: readonly Point3[];
  readonly uvs: readonly Point2[];
  /** Placement tint bytes, with sRGB RGB and linear alpha. */
  readonly tints: readonly (readonly [number, number, number, number])[];
  readonly triangles: readonly (readonly [number, number, number])[];
  readonly renderOrder: number;
  readonly params: {
    readonly colorTexture: string;
    readonly masks: readonly [Mask, Mask, Mask];
    readonly tintMask: string | null;
    readonly address: readonly [Address, Address];
    readonly colorScroll: Point2;
    readonly colorBoost: number;
    readonly colorTint: Point3;
    readonly opacityScale: number;
    readonly fresnel: Fade;
    readonly fresnelExponent: number;
    readonly fade: Fade;
    readonly fadeDistance: number;
    readonly fogEnabled: boolean;
    readonly blend: 'translucent' | 'additive';
    readonly twoSided: boolean;
    readonly flipBackfaceNormals: boolean;
    readonly depthTest: boolean;
    readonly depthFeather: { readonly distance: number; readonly falloff: number } | null;
  };
}

export interface SkyEffectsBundle {
  readonly layers: readonly SkyEffectLayer[];
}

type TextureRole = 'color' | 'mask';
type SkyTexture = { readonly value: Texture; readonly unitMask: boolean };

export interface SkyEffectsOptions {
  /** Look up placed material texture paths in the sky prefab's search order. */
  readonly texture: (path: string, role: TextureRole) => AssetTexture | null;
  /** The sky pass's mapFogUniforms with its world scale and origin applied. */
  readonly fog?: Readonly<Record<string, IUniform>>;
  readonly fogOwnCube?: boolean;
}

/** Depth from an opaque-only pass with the same projection and pixel coordinates. */
export interface SkyEffectsDepth {
  readonly texture: DepthTexture;
  /** X, Y, width and height in bottom-left device pixels. */
  readonly viewport: Vector4;
}

const WRAP = { repeat: RepeatWrapping, mirror: MirroredRepeatWrapping, clamp: ClampToEdgeWrapping };

// Source 2's installed csgo_effects Vulkan variant, with the scene's shared fog.
// Shape and noise modulate coverage. The blend unit weights the unchanged HDR RGB by it.
const VERTEX = `
  in vec4 effectTint;
  uniform float effectSeconds;
  uniform vec2 colorScroll;
  out vec2 effectUv;
  out vec3 skyPosition;
  out vec3 skyNormal;
  out vec4 placementTint;

  void main() {
    effectUv = uv + colorScroll * effectSeconds;
    skyPosition = (modelMatrix * vec4(position, 1.0)).xyz;
    skyNormal = mat3(modelMatrix) * normal;
    vec3 rgb = effectTint.rgb;
    placementTint = vec4(
      mix(pow((rgb + 0.055) / 1.055, vec3(2.4)), rgb / 12.92, lessThanEqual(rgb, vec3(0.04045))),
      effectTint.a
    );
    gl_Position = projectionMatrix * viewMatrix * vec4(skyPosition, 1.0);
  }
`;

const fragmentShader = () => `
  uniform sampler2D colorTexture;
  uniform sampler2D mask1;
  uniform sampler2D mask2;
  uniform sampler2D mask3;
  uniform sampler2D tintMask;
  uniform vec2 maskScale[3];
  uniform vec2 maskPan[3];
  uniform float effectSeconds;
  uniform vec3 colorTint;
  uniform float colorBoost;
  uniform float opacityScale;
  uniform vec3 fresnel;
  uniform float fresnelExponent;
  uniform vec3 distanceFade;
  uniform float fadeDistance;

  in vec2 effectUv;
  in vec3 skyPosition;
  in vec3 skyNormal;
  in vec4 placementTint;
  layout(location = 0) out vec4 effectColor;

  #ifdef EFFECT_FOG
    ${MAP_FOG_GLSL}
  #endif

  #ifdef EFFECT_DEPTH_FEATHER
    uniform sampler2D opaqueSkyDepth;
    uniform mat4 inverseSkyProjection;
    uniform vec4 skyViewport;
    uniform vec2 depthFeather;

    vec3 viewPoint(vec2 ndc, float depth) {
      vec4 point = inverseSkyProjection * vec4(ndc, depth * 2.0 - 1.0, 1.0);
      return point.xyz / point.w;
    }

    float feather() {
      float depth = texelFetch(opaqueSkyDepth, ivec2(gl_FragCoord.xy), 0).r;
      if (depth >= 1.0) return 1.0;
      vec2 ndc = (gl_FragCoord.xy - skyViewport.xy) / skyViewport.zw * 2.0 - 1.0;
      float separation = distance(viewPoint(ndc, depth), viewPoint(ndc, gl_FragCoord.z));
      float factor = clamp(separation / max(depthFeather.x, 1e-6), 0.0, 1.0);
      #ifdef EFFECT_FEATHER_FALLOFF
        return pow(factor, depthFeather.y);
      #else
        return factor;
      #endif
    }
  #endif

  void main() {
    vec4 color = texture(colorTexture, effectUv);
    float coverage = 1.0;
    #ifdef EFFECT_MASK1
      coverage *= texture(mask1, effectUv * maskScale[0] + maskPan[0] * effectSeconds).r;
    #endif
    #ifdef EFFECT_MASK2
      coverage *= texture(mask2, effectUv * maskScale[1] + maskPan[1] * effectSeconds).r;
    #endif
    #ifdef EFFECT_MASK3
      coverage *= texture(mask3, effectUv * maskScale[2] + maskPan[2] * effectSeconds).r;
    #endif
    vec3 viewRay = cameraPosition - skyPosition;
    vec3 facingNormal = normalize(skyNormal);
    #ifdef EFFECT_FLIP_BACKFACE
      facingNormal *= gl_FrontFacing ? 1.0 : -1.0;
    #endif
    float nDotV = clamp(dot(normalize(viewRay), facingNormal), 0.0, 1.0);
    float angle = clamp(pow(nDotV, fresnelExponent) * fresnel.z, 0.0, 1.0);
    #ifdef EFFECT_DISTANCE_FADE
      float distanceFactor = clamp(length(viewRay) / abs(fadeDistance), 0.0, 1.0);
      float fade = max(0.0, mix(distanceFade.x, distanceFade.y, distanceFactor));
    #else
      float fade = max(0.0, distanceFade.y);
    #endif
    #ifdef EFFECT_DISTANCE_FALLOFF
      fade = pow(fade, distanceFade.z);
    #endif
    float alpha = color.a * placementTint.a * opacityScale * coverage * mix(fresnel.x, fresnel.y, angle) * fade;
    #ifdef EFFECT_DEPTH_FEATHER
      alpha *= feather();
    #endif
    vec3 tint = placementTint.rgb * colorTint;
    #ifdef EFFECT_TINT_MASK
      tint = mix(vec3(1.0), tint, texture(tintMask, effectUv).r);
    #endif
    vec3 radiance = color.rgb * tint * colorBoost;
    #ifdef EFFECT_FOG
      vec4 fog = mapFogTransfer(skyPosition, cameraPosition);
      #ifdef EFFECT_ADDITIVE
        alpha *= fog.a;
      #else
        radiance = radiance * fog.a + fog.rgb;
      #endif
    #endif
    effectColor = vec4(radiance, alpha);
  }
`;

function geometryFor(layer: SkyEffectLayer): BufferGeometry {
  return new BufferGeometry()
    .setIndex(layer.triangles.flat())
    .setAttribute('position', new Float32BufferAttribute(layer.positions.flatMap(sourcePoint), 3))
    .setAttribute('normal', new Float32BufferAttribute(layer.normals.flatMap(sourcePoint), 3))
    .setAttribute('uv', new Float32BufferAttribute(layer.uvs.flat(), 2))
    .setAttribute('effectTint', new BufferAttribute(new Uint8Array(layer.tints.flat()), 4, true));
}

/** Add root to the 3D sky scene and render with its camera into the linear HDR target. */
export class SkyEffectsRenderer {
  readonly root = new Group();
  readonly featheredRoot = new Group();
  private readonly time = { value: 0 };
  private readonly textures = new Map<string, SkyTexture>();
  private readonly meshes: Mesh<BufferGeometry, ShaderMaterial>[] = [];
  private readonly feathered: Mesh<BufferGeometry, ShaderMaterial>[] = [];
  private readonly opaqueDepth = { value: null as DepthTexture | null };
  private readonly viewport = { value: new Vector4() };
  private readonly inverseProjection = { value: new Matrix4() };
  private readonly viewProjection = new Matrix4();
  private readonly frustum = new Frustum();

  constructor(bundle: SkyEffectsBundle, options: SkyEffectsOptions) {
    try {
      for (const layer of bundle.layers) {
        this.addLayer(layer, options);
      }
    } catch (error) {
      this.dispose();
      throw error;
    }
  }

  /** Absolute replay time, so pause, reverse and seek revisit the same mask coordinates. */
  update(seconds: number): void {
    this.time.value = seconds;
  }

  needsOpaqueDepth(camera: PerspectiveCamera): boolean {
    if (this.feathered.length === 0) return false;
    this.frustum.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    return this.feathered.some((mesh) => this.frustum.intersectsObject(mesh));
  }

  /** Feathered layers require a separate opaque depth capture to avoid sampling the draw target. */
  setOpaqueDepth(depth: SkyEffectsDepth | null): void {
    this.opaqueDepth.value = depth?.texture ?? null;
    if (depth) this.viewport.value.copy(depth.viewport);
    for (const mesh of this.feathered) mesh.visible = depth !== null;
  }

  dispose(): void {
    this.root.removeFromParent();
    this.root.clear();
    this.featheredRoot.removeFromParent();
    this.featheredRoot.clear();
    for (const mesh of this.meshes) {
      mesh.geometry.dispose();
      mesh.material.dispose();
    }
    for (const texture of this.textures.values()) texture.value.dispose();
    this.meshes.length = 0;
    this.feathered.length = 0;
    this.textures.clear();
    this.opaqueDepth.value = null;
  }

  private texture(path: string | null, role: TextureRole, address: readonly [Address, Address],
    load: SkyEffectsOptions['texture']): SkyTexture {
    const key = path === null ? '' : JSON.stringify([path, role, ...address]);
    const existing = this.textures.get(key);
    if (existing) return existing;
    const source = path === null ? null : load(path, role);
    const texture = source === null
      ? new DataTexture(new Uint8Array([255, 255, 255, 255]), 1, 1)
      : createTexture(source, role === 'color');
    texture.wrapS = WRAP[address[0]];
    texture.wrapT = WRAP[address[1]];
    texture.needsUpdate = true;
    // Source's default mask is a single white r8 block. Missing masks also
    // contribute one. Drop those texture taps when building the shader.
    const unitMask = source === null || (source.encoding === 'r8' && source.mips.every(
      ({ data }) => data.length <= 16 && data.every((value) => value === 255),
    ));
    const uniform = { value: texture, unitMask };
    this.textures.set(key, uniform);
    return uniform;
  }

  private addLayer(layer: SkyEffectLayer, options: SkyEffectsOptions): void {
    const p = layer.params;
    const texture = (path: string | null, role: TextureRole) => this.texture(path, role, p.address, options.texture);
    const colorTexture = texture(p.colorTexture, 'color');
    const mask1 = texture(p.masks[0].texture, 'mask');
    const mask2 = texture(p.masks[1].texture, 'mask');
    const mask3 = texture(p.masks[2].texture, 'mask');
    const tintMask = texture(p.tintMask, 'mask');
    const additive = p.blend === 'additive';
    const defines: Record<string, number> = {};
    if (additive) defines.EFFECT_ADDITIVE = 1;
    if (p.fogEnabled && options.fog) defines.EFFECT_FOG = 1;
    if (p.fogEnabled && options.fogOwnCube) defines.MAP_FOG_OWN_CUBE = 1;
    if (p.flipBackfaceNormals) defines.EFFECT_FLIP_BACKFACE = 1;
    if (p.depthFeather) {
      defines.EFFECT_DEPTH_FEATHER = 1;
      if (p.depthFeather.falloff !== 1) defines.EFFECT_FEATHER_FALLOFF = 1;
    }
    if (p.fadeDistance !== 0) defines.EFFECT_DISTANCE_FADE = 1;
    if (p.fade.falloff !== 1) defines.EFFECT_DISTANCE_FALLOFF = 1;
    if (!mask1.unitMask) defines.EFFECT_MASK1 = 1;
    if (!mask2.unitMask) defines.EFFECT_MASK2 = 1;
    if (!mask3.unitMask) defines.EFFECT_MASK3 = 1;
    if (!tintMask.unitMask) defines.EFFECT_TINT_MASK = 1;
    const material = new ShaderMaterial({
      glslVersion: GLSL3,
      vertexShader: VERTEX,
      fragmentShader: fragmentShader(),
      defines,
      uniforms: {
        ...options.fog,
        effectSeconds: this.time,
        colorTexture,
        mask1, mask2, mask3, tintMask,
        maskScale: { value: new Float32Array(p.masks.flatMap((mask) => mask.scale)) },
        maskPan: { value: new Float32Array(p.masks.flatMap((mask) => mask.panSpeed)) },
        colorScroll: { value: p.colorScroll },
        colorTint: { value: new Color().setRGB(...p.colorTint, SRGBColorSpace) },
        colorBoost: { value: p.colorBoost },
        opacityScale: { value: p.opacityScale },
        fresnel: { value: [p.fresnel.min, p.fresnel.max, p.fresnel.falloff] },
        fresnelExponent: { value: p.fresnelExponent },
        distanceFade: { value: [p.fade.min, p.fade.max, p.fade.falloff] },
        fadeDistance: { value: p.fadeDistance },
        depthFeather: { value: p.depthFeather && [p.depthFeather.distance, p.depthFeather.falloff] },
        opaqueSkyDepth: this.opaqueDepth,
        skyViewport: this.viewport,
        inverseSkyProjection: this.inverseProjection,
      },
      side: p.twoSided ? DoubleSide : FrontSide,
      forceSinglePass: true,
      transparent: true,
      blending: additive ? AdditiveBlending : NormalBlending,
      premultipliedAlpha: false,
      depthTest: p.depthTest,
      depthWrite: false,
      toneMapped: false,
    });
    const mesh = new Mesh(geometryFor(layer), material);
    mesh.name = layer.material;
    mesh.renderOrder = layer.renderOrder;
    if (p.depthFeather) {
      mesh.visible = this.opaqueDepth.value !== null;
      mesh.onBeforeRender = (_renderer, _scene, camera) => {
        this.inverseProjection.value.copy(camera.projectionMatrixInverse);
        material.uniformsNeedUpdate = true;
      };
      this.feathered.push(mesh);
    }
    this.meshes.push(mesh);
    (p.depthFeather ? this.featheredRoot : this.root).add(mesh);
  }
}
