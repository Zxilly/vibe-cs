import {
  AdditiveBlending, BufferAttribute, BufferGeometry, ClampToEdgeWrapping, Color, DataTexture,
  DepthTexture, DoubleSide, Float32BufferAttribute, FrontSide, Frustum, Group, Matrix4, Mesh,
  MirroredRepeatWrapping, NormalBlending, RepeatWrapping, SRGBColorSpace, Vector2, Vector3, Vector4,
  type PerspectiveCamera, type Texture,
} from 'three';
import {
  Fn, If, abs, attribute, cameraProjectionMatrix, cameraViewMatrix, clamp, cos, distance, dot,
  faceDirection, float, int, ivec2, length, max, mix, modelWorldMatrix, normalLocal, normalize,
  positionLocal, pow, screenCoordinate, sin, texture, textureLoad, uniform, uv,
  varyingProperty, vec2, vec3, vec4,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, type CubeTextureNode, type Node, type TextureNode, type UniformNode,
} from 'three/webgpu';

import type { AssetTexture } from '../../data/assetContainer';
import { tslMapFogTransfer, type MapFogUniforms } from './mapAtmosphereShader';
import { createTexture } from './mapSceneTextures';
import { sourcePoint, type Point3 } from './sceneMath';

const SKY_EFFECT_CONFIG = {
  turnsToRadians: 6.2831854820251465,
  unitMaskEncoding: 'r8',
  unitMaskMaxBytes: 16,
  whiteByte: 255,
  srgbThreshold: 0.04045,
  srgbSlope: 12.92,
  srgbOffset: 0.055,
  srgbScale: 1.055,
  srgbExponent: 2.4,
  epsilon: 1e-6,
  userDataKey: 'skyEffect',
} as const;

const SKY_TEXTURE_ROLE = {
  color: 'color',
  mask: 'mask',
} as const;

const SKY_BLEND_MODE = {
  translucent: 'translucent',
  additive: 'additive',
} as const;

const SKY_ATTRIBUTE = {
  position: 'position',
  normal: 'normal',
  uv: 'uv',
  effectTint: 'effectTint',
} as const;

const PLACEHOLDER_SKY_DEPTH = new DepthTexture(1, 1);

function mat4Col(matrix: Node<'mat4'>, index: number): Node<'vec4'> {
  return (matrix as unknown as { element(i: number): Node<'vec4'> }).element(index);
}

export interface SkyBackdropUniforms {
  readonly skyCube: CubeTextureNode;
  readonly skyIntensity: UniformNode<'vec3', Vector3>;
  readonly skyBackdrop: UniformNode<'vec3', Vector3>; // material rotation in turns, horizon offset, render-only gain
  readonly skyYaw: UniformNode<'vec2', Vector2>;
}

/** `sky_vulkan_50_ps 0-0`. Evaluates the 2D sky backdrop cubemap radiance in pure TSL. */
export function tslSkyBackdropRadiance(
  directionNode: Node<'vec3'>,
  sky: SkyBackdropUniforms,
): Node<'vec3'> {
  const sourceDir = vec3(directionNode.x, directionNode.z.negate(), directionNode.y);
  const rotated = vec3(
    sky.skyYaw.x.mul(sourceDir.x).add(sky.skyYaw.y.mul(sourceDir.y)),
    sky.skyYaw.y.negate().mul(sourceDir.x).add(sky.skyYaw.x.mul(sourceDir.y)),
    sourceDir.z,
  );
  const ray = normalize(rotated);
  const angle = sky.skyBackdrop.x.mul(SKY_EFFECT_CONFIG.turnsToRadians);
  const s = sin(angle);
  const c = cos(angle);
  const lookup = normalize(vec3(
    c.mul(ray.x).sub(s.mul(ray.y)),
    s.mul(ray.x).add(c.mul(ray.y)),
    ray.z.add(sky.skyBackdrop.y),
  ));
  return max(sky.skyCube.sample(lookup).level(float(0)).rgb.mul(sky.skyIntensity).mul(sky.skyBackdrop.z), vec3(0.0));
}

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
    readonly blend: (typeof SKY_BLEND_MODE)[keyof typeof SKY_BLEND_MODE];
    readonly twoSided: boolean;
    readonly flipBackfaceNormals: boolean;
    readonly depthTest: boolean;
    readonly depthFeather: { readonly distance: number; readonly falloff: number } | null;
  };
}

export interface SkyEffectsBundle {
  readonly layers: readonly SkyEffectLayer[];
}

type TextureRole = (typeof SKY_TEXTURE_ROLE)[keyof typeof SKY_TEXTURE_ROLE];
type SkyTexture = { readonly texture: Texture; readonly node: TextureNode; readonly unitMask: boolean };

export interface SkyEffectsOptions {
  /** Look up placed material texture paths in the sky prefab's search order. */
  readonly texture: (path: string, role: TextureRole) => AssetTexture | null;
  /** The sky pass's fog uniforms with its world scale and origin applied. */
  readonly fog?: MapFogUniforms;
  /** Optional sky cube node used when fog shares the pass sky cube instead of its own cube. */
  readonly fogCube?: CubeTextureNode;
}

/** Depth from an opaque-only pass with the same projection and pixel coordinates. */
export interface SkyEffectsDepth {
  readonly texture: DepthTexture;
  /** X, Y, width and height in device pixels. */
  readonly viewport: Vector4;
}

export interface SkyEffectLayerMeta {
  readonly effectSeconds: UniformNode<'float', number>;
  readonly colorTexture: TextureNode;
  readonly mask1: TextureNode;
  readonly mask2: TextureNode;
  readonly mask3: TextureNode;
  readonly tintMask: TextureNode;
  readonly colorScroll: UniformNode<'vec2', Vector2>;
  readonly colorTint: UniformNode<'color', Color>;
  readonly colorBoost: UniformNode<'float', number>;
  readonly opacityScale: UniformNode<'float', number>;
  readonly fresnel: UniformNode<'vec3', Vector3>;
  readonly fresnelExponent: UniformNode<'float', number>;
  readonly distanceFade: UniformNode<'vec3', Vector3>;
  readonly fadeDistance: UniformNode<'float', number>;
  readonly opaqueSkyDepth: TextureNode;
  readonly skyViewport: UniformNode<'vec4', Vector4>;
  readonly fog: MapFogUniforms | null;
  readonly maskScales: readonly [UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>];
  readonly maskPans: readonly [UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>, UniformNode<'vec2', Vector2>];
  readonly features: {
    readonly additive: boolean;
    readonly fog: boolean;
    readonly flipBackface: boolean;
    readonly depthFeather: boolean;
    readonly featherFalloff: boolean;
    readonly distanceFade: boolean;
    readonly distanceFalloff: boolean;
    readonly mask1: boolean;
    readonly mask2: boolean;
    readonly mask3: boolean;
    readonly tintMask: boolean;
  };
}

const WRAP = {
  repeat: RepeatWrapping,
  mirror: MirroredRepeatWrapping,
  clamp: ClampToEdgeWrapping,
} as const satisfies Record<Address, number>;

function geometryFor(layer: SkyEffectLayer): BufferGeometry {
  return new BufferGeometry()
    .setIndex(layer.triangles.flat())
    .setAttribute(SKY_ATTRIBUTE.position, new Float32BufferAttribute(layer.positions.flatMap(sourcePoint), 3))
    .setAttribute(SKY_ATTRIBUTE.normal, new Float32BufferAttribute(layer.normals.flatMap(sourcePoint), 3))
    .setAttribute(SKY_ATTRIBUTE.uv, new Float32BufferAttribute(layer.uvs.flat(), 2))
    .setAttribute(SKY_ATTRIBUTE.effectTint, new BufferAttribute(new Uint8Array(layer.tints.flat()), 4, true));
}

/** Add root to the 3D sky scene and render with its camera into the linear HDR target. */
export class SkyEffectsRenderer {
  readonly root = new Group();
  readonly featheredRoot = new Group();
  private readonly time = uniform(0);
  private readonly textures = new Map<string, SkyTexture>();
  private readonly meshes: Mesh<BufferGeometry, MeshBasicNodeMaterial>[] = [];
  private readonly feathered: Mesh<BufferGeometry, MeshBasicNodeMaterial>[] = [];
  private readonly opaqueDepth = texture(PLACEHOLDER_SKY_DEPTH);
  private hasOpaqueDepth = false;
  private readonly viewport = uniform(new Vector4());
  private readonly inverseProjection = uniform(new Matrix4());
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
    this.hasOpaqueDepth = depth !== null;
    this.opaqueDepth.value = depth?.texture ?? PLACEHOLDER_SKY_DEPTH;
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
    for (const entry of this.textures.values()) entry.texture.dispose();
    this.meshes.length = 0;
    this.feathered.length = 0;
    this.textures.clear();
    this.hasOpaqueDepth = false;
    this.opaqueDepth.value = PLACEHOLDER_SKY_DEPTH;
  }

  private texture(
    path: string | null,
    role: TextureRole,
    address: readonly [Address, Address],
    load: SkyEffectsOptions['texture'],
  ): SkyTexture {
    const key = path === null ? '' : JSON.stringify([path, role, ...address]);
    const existing = this.textures.get(key);
    if (existing) return existing;
    const source = path === null ? null : load(path, role);
    const { whiteByte, unitMaskEncoding, unitMaskMaxBytes } = SKY_EFFECT_CONFIG;
    const tex = source === null
      ? new DataTexture(new Uint8Array([whiteByte, whiteByte, whiteByte, whiteByte]), 1, 1)
      : createTexture(source, role === SKY_TEXTURE_ROLE.color);
    tex.wrapS = WRAP[address[0]];
    tex.wrapT = WRAP[address[1]];
    tex.needsUpdate = true;
    // Source's default mask is a single white r8 block. Missing masks also
    // contribute one. Drop those texture taps when building the TSL graph.
    const unitMask = source === null || (source.encoding === unitMaskEncoding && source.mips.every(
      ({ data }) => data.length <= unitMaskMaxBytes && data.every((value) => value === whiteByte),
    ));
    const entry: SkyTexture = { texture: tex, node: texture(tex), unitMask };
    this.textures.set(key, entry);
    return entry;
  }

  private addLayer(layer: SkyEffectLayer, options: SkyEffectsOptions): void {
    const p = layer.params;
    const loadTex = (path: string | null, role: TextureRole) => this.texture(path, role, p.address, options.texture);
    const colorTexture = loadTex(p.colorTexture, SKY_TEXTURE_ROLE.color);
    const mask1 = loadTex(p.masks[0].texture, SKY_TEXTURE_ROLE.mask);
    const mask2 = loadTex(p.masks[1].texture, SKY_TEXTURE_ROLE.mask);
    const mask3 = loadTex(p.masks[2].texture, SKY_TEXTURE_ROLE.mask);
    const tintMask = loadTex(p.tintMask, SKY_TEXTURE_ROLE.mask);
    const additive = p.blend === SKY_BLEND_MODE.additive;
    const useFog = p.fogEnabled && options.fog !== undefined;
    const useDepthFeather = p.depthFeather !== null;
    const useFeatherFalloff = p.depthFeather !== null && p.depthFeather.falloff !== 1;
    const useDistanceFade = p.fadeDistance !== 0;
    const useDistanceFalloff = p.fade.falloff !== 1;

    const colorScroll = uniform(new Vector2(p.colorScroll[0], p.colorScroll[1]));
    const colorTint = uniform(new Color().setRGB(...p.colorTint, SRGBColorSpace));
    const colorBoost = uniform(p.colorBoost);
    const opacityScale = uniform(p.opacityScale);
    const fresnel = uniform(new Vector3(p.fresnel.min, p.fresnel.max, p.fresnel.falloff));
    const fresnelExponent = uniform(p.fresnelExponent);
    const distanceFade = uniform(new Vector3(p.fade.min, p.fade.max, p.fade.falloff));
    const fadeDistance = uniform(p.fadeDistance);
    const depthFeatherUniform = uniform(new Vector2(p.depthFeather?.distance ?? 1, p.depthFeather?.falloff ?? 1));
    const maskScales = [
      uniform(new Vector2(p.masks[0].scale[0], p.masks[0].scale[1])),
      uniform(new Vector2(p.masks[1].scale[0], p.masks[1].scale[1])),
      uniform(new Vector2(p.masks[2].scale[0], p.masks[2].scale[1])),
    ] as const;
    const maskPans = [
      uniform(new Vector2(p.masks[0].panSpeed[0], p.masks[0].panSpeed[1])),
      uniform(new Vector2(p.masks[1].panSpeed[0], p.masks[1].panSpeed[1])),
      uniform(new Vector2(p.masks[2].panSpeed[0], p.masks[2].panSpeed[1])),
    ] as const;

    const vEffectUv = varyingProperty('vec2', 'vSkyEffectUv');
    const vSkyPos = varyingProperty('vec3', 'vSkyEffectPos');
    const vSkyNormal = varyingProperty('vec3', 'vSkyEffectNormal');
    const vPlacementTint = varyingProperty('vec4', 'vSkyPlacementTint');
    const vClipZW = varyingProperty('vec2', 'vSkyEffectClipZW');

    const material = new MeshBasicNodeMaterial({
      side: p.twoSided ? DoubleSide : FrontSide,
      forceSinglePass: true,
      transparent: true,
      blending: additive ? AdditiveBlending : NormalBlending,
      premultipliedAlpha: false,
      depthTest: p.depthTest,
      depthWrite: false,
      toneMapped: false,
    });

    material.vertexNode = Fn(() => {
      vEffectUv.assign(uv().add(colorScroll.mul(this.time)));
      const worldPos = modelWorldMatrix.mul(vec4(positionLocal, 1.0)).xyz;
      vSkyPos.assign(worldPos);
      vSkyNormal.assign(modelWorldMatrix.mul(vec4(normalLocal, 0.0)).xyz);
      const rawTint = attribute(SKY_ATTRIBUTE.effectTint, 'vec4');
      const rgb = rawTint.rgb;
      const high = pow(max(rgb.add(SKY_EFFECT_CONFIG.srgbOffset).div(SKY_EFFECT_CONFIG.srgbScale), vec3(0.0)), vec3(SKY_EFFECT_CONFIG.srgbExponent));
      const low = rgb.div(SKY_EFFECT_CONFIG.srgbSlope);
      const linearRgb = mix(high, low, rgb.lessThanEqual(SKY_EFFECT_CONFIG.srgbThreshold).toVec3());
      vPlacementTint.assign(vec4(linearRgb, rawTint.a));
      const clip = cameraProjectionMatrix.mul(cameraViewMatrix.mul(vec4(worldPos, 1.0)));
      vClipZW.assign(vec2(clip.z, clip.w));
      return clip;
    })();

    material.outputNode = Fn(() => {
      const baseColor = colorTexture.node.sample(vEffectUv);
      const coverage = float(1.0).toVar();
      if (!mask1.unitMask) {
        coverage.mulAssign(mask1.node.sample(vEffectUv.mul(maskScales[0]).add(maskPans[0].mul(this.time))).r);
      }
      if (!mask2.unitMask) {
        coverage.mulAssign(mask2.node.sample(vEffectUv.mul(maskScales[1]).add(maskPans[1].mul(this.time))).r);
      }
      if (!mask3.unitMask) {
        coverage.mulAssign(mask3.node.sample(vEffectUv.mul(maskScales[2]).add(maskPans[2].mul(this.time))).r);
      }

      const v0 = mat4Col(cameraViewMatrix, 0);
      const v1 = mat4Col(cameraViewMatrix, 1);
      const v2 = mat4Col(cameraViewMatrix, 2);
      const eyePos = mat4Col(cameraViewMatrix, 3).xyz.negate();
      // Derive camera world position from inverse view / cameraPosition node
      const viewRay = vec3(
        v0.x.mul(eyePos.x).add(v0.y.mul(eyePos.y)).add(v0.z.mul(eyePos.z)),
        v1.x.mul(eyePos.x).add(v1.y.mul(eyePos.y)).add(v1.z.mul(eyePos.z)),
        v2.x.mul(eyePos.x).add(v2.y.mul(eyePos.y)).add(v2.z.mul(eyePos.z)),
      ).sub(vSkyPos);

      const rawNormal = normalize(vSkyNormal);
      const facingNormal = p.flipBackfaceNormals
        ? rawNormal.mul(faceDirection)
        : rawNormal;
      const nDotV = clamp(dot(normalize(viewRay), facingNormal), 0.0, 1.0);
      const angle = clamp(pow(nDotV, fresnelExponent).mul(fresnel.z), 0.0, 1.0);

      const fadeBase = useDistanceFade
        ? max(float(0.0), mix(distanceFade.x, distanceFade.y, clamp(length(viewRay).div(max(float(Math.abs(p.fadeDistance)), float(SKY_EFFECT_CONFIG.epsilon))), 0.0, 1.0)))
        : max(float(0.0), distanceFade.y);
      const fade = useDistanceFalloff ? pow(fadeBase, distanceFade.z) : fadeBase;

      const alpha = baseColor.a
        .mul(vPlacementTint.a)
        .mul(opacityScale)
        .mul(coverage)
        .mul(mix(fresnel.x, fresnel.y, angle))
        .mul(fade)
        .toVar();

      if (useDepthFeather) {
        const px = ivec2(screenCoordinate.x.toInt(), screenCoordinate.y.toInt());
        const sceneDepth = textureLoad(this.opaqueDepth, px, int(0)).r;
        const featherFactor = float(1.0).toVar();
        If(sceneDepth.lessThan(1.0), () => {
          const ndc = vec2(
            screenCoordinate.x.sub(this.viewport.x).div(max(this.viewport.z, float(1.0))).mul(2.0).sub(1.0),
            float(1.0).sub(screenCoordinate.y.sub(this.viewport.y).div(max(this.viewport.w, float(1.0))).mul(2.0)),
          );
          const unproject = (d: Node<'float'>): Node<'vec3'> => {
            const pt = this.inverseProjection.mul(vec4(ndc, d, 1.0));
            return pt.xyz.div(max(abs(pt.w), float(SKY_EFFECT_CONFIG.epsilon)));
          };
          const fragZ = vClipZW.x.div(max(vClipZW.y, float(SKY_EFFECT_CONFIG.epsilon)));
          const separation = distance(unproject(sceneDepth), unproject(fragZ));
          const factor = clamp(separation.div(max(depthFeatherUniform.x, float(SKY_EFFECT_CONFIG.epsilon))), 0.0, 1.0);
          featherFactor.assign(useFeatherFalloff ? pow(factor, depthFeatherUniform.y) : factor);
        });
        alpha.mulAssign(featherFactor);
      }

      const baseTint = vPlacementTint.rgb.mul(colorTint.rgb);
      const tint = !tintMask.unitMask
        ? mix(vec3(1.0), baseTint, tintMask.node.sample(vEffectUv).r)
        : baseTint;
      const radiance = baseColor.rgb.mul(tint).mul(colorBoost).toVar();

      if (useFog && options.fog !== undefined) {
        const cameraWorld = viewRay.add(vSkyPos);
        const fog = tslMapFogTransfer(vSkyPos, cameraWorld, options.fog, options.fogCube);
        if (additive) {
          alpha.mulAssign(fog.a);
        } else {
          radiance.assign(radiance.mul(fog.a).add(fog.rgb));
        }
      }

      return vec4(radiance, alpha);
    })();

    const meta: SkyEffectLayerMeta = {
      effectSeconds: this.time,
      colorTexture: colorTexture.node,
      mask1: mask1.node,
      mask2: mask2.node,
      mask3: mask3.node,
      tintMask: tintMask.node,
      colorScroll,
      colorTint,
      colorBoost,
      opacityScale,
      fresnel,
      fresnelExponent,
      distanceFade,
      fadeDistance,
      opaqueSkyDepth: this.opaqueDepth,
      skyViewport: this.viewport,
      fog: useFog ? options.fog : null,
      maskScales,
      maskPans,
      features: {
        additive,
        fog: useFog,
        flipBackface: p.flipBackfaceNormals,
        depthFeather: useDepthFeather,
        featherFalloff: useFeatherFalloff,
        distanceFade: useDistanceFade,
        distanceFalloff: useDistanceFalloff,
        mask1: !mask1.unitMask,
        mask2: !mask2.unitMask,
        mask3: !mask3.unitMask,
        tintMask: !tintMask.unitMask,
      },
    };
    material.userData[SKY_EFFECT_CONFIG.userDataKey] = meta;

    const mesh = new Mesh(geometryFor(layer), material);
    mesh.name = layer.material;
    mesh.renderOrder = layer.renderOrder;
    if (useDepthFeather) {
      mesh.visible = this.hasOpaqueDepth;
      mesh.onBeforeRender = (_renderer, _scene, camera) => {
        this.inverseProjection.value.copy(camera.projectionMatrixInverse);
      };
      this.feathered.push(mesh);
    }
    this.meshes.push(mesh);
    (useDepthFeather ? this.featheredRoot : this.root).add(mesh);
  }
}
