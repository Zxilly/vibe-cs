import {
  Box3,
  BufferGeometry,
  Color,
  Data3DTexture,
  DataTexture,
  Float32BufferAttribute,
  FloatType,
  Frustum,
  HalfFloatType,
  IntType,
  LinearFilter,
  Matrix4,
  Mesh,
  NearestFilter,
  RedFormat,
  RedIntegerFormat,
  RGFormat,
  RGBAFormat,
  Scene,
  UnsignedByteType,
  Vector2,
  Vector3,
  Vector4,
  type DepthTexture,
  type PerspectiveCamera,
  type PixelFormat,
  type Texture,
} from 'three';
import { texture, texture3D, uniform } from 'three/tsl';
import { RenderTarget, type NodeMaterial, type WebGPURenderer } from 'three/webgpu';

import type { MapActorProbeUniforms } from './mapActorProbes';
import { SmokeAtlas } from './smokeAtlas';
import { SMOKE_BULLET_LIMIT } from './smokeBulletChannels';
import type { SmokeNoiseTextures } from './smokeNoiseTexture';
import { SMOKE_TILE, type SmokeRayContext } from './smokeRayShader';
import {
  createSmokeColourMaterial,
  createSmokeCompositeMaterial,
  createSmokeDepthReductionMaterial,
  createSmokeEdgeMaskMaterial,
  createSmokeEdgeRayMaterial,
  createSmokeHalfMaterial,
  createSmokeMomentMaterial,
  createSmokePacketMaterial,
  type SmokeReprojectInputs,
} from './smokeResolveShader';
import type { SmokeSceneLight, SmokeVolume } from './smokeVolume';

const SMOKE_PIPELINE_CONFIG = {
  recordHeaderTexels: 16,
  recordWidth: 16 + 2 * SMOKE_BULLET_LIMIT,
  recordChannels: 4,
  resolvePaddingPx: 8,
  compositeRenderOrder: 31,
  maxTileTextureWidth: 1024,
  defaultDepthRange: [1, 1000] as const,
  defaultSunDirection: [0, 1, 0] as const,
  defaultSunColor: [1, 1, 1] as const,
  defaultToneCurve: [0, 1, 0, 0] as const,
  defaultToneRange: [1, 1, 16, 1] as const,
  aabbCorners: 8,
  tileIndexPairStride: 2,
  webgpuFeatures: {
    float32Blendable: 'float32-blendable',
  },
} as const;

const HALF = HalfFloatType;
const FULL = FloatType;

type SmokeTargetDataType = typeof HALF | typeof FULL | typeof UnsignedByteType;
type Plane = readonly [PixelFormat, SmokeTargetDataType];

function createTarget(planes: readonly Plane[], stencil = false): RenderTarget {
  const buffer = new RenderTarget(1, 1, {
    count: planes.length,
    depthBuffer: stencil,
    stencilBuffer: stencil,
    generateMipmaps: false,
    minFilter: NearestFilter,
    magFilter: NearestFilter,
  });
  for (const [index, [format, type]] of planes.entries()) {
    buffer.textures[index]!.format = format;
    buffer.textures[index]!.type = type;
  }
  return buffer;
}

function createPlaceholder2D(format: PixelFormat, type: typeof FloatType | typeof HalfFloatType | typeof UnsignedByteType | typeof IntType): DataTexture {
  const data = type === FloatType
    ? new Float32Array(4)
    : type === HalfFloatType
      ? new Uint16Array(4)
      : type === IntType
        ? new Int32Array(1)
        : new Uint8Array(4);
  const tex = new DataTexture(data, 1, 1, format, type);
  tex.minFilter = tex.magFilter = NearestFilter;
  tex.needsUpdate = true;
  return tex;
}

function createPlaceholder3D(type: typeof UnsignedByteType | typeof HalfFloatType, format: PixelFormat = RGBAFormat): Data3DTexture {
  const channels = format === RGFormat ? 2 : 4;
  const data = type === HalfFloatType ? new Uint16Array(channels) : new Uint8Array(channels);
  const tex = new Data3DTexture(data, 1, 1, 1);
  tex.format = format;
  tex.type = type;
  tex.minFilter = tex.magFilter = LinearFilter;
  tex.needsUpdate = true;
  return tex;
}

export class SmokeTargets {
  readonly halfDepth = createTarget([[RedFormat, FULL]]);
  readonly quarterDepth = createTarget([[RedFormat, FULL]]);
  readonly packet = createTarget([[RGBAFormat, HALF], [RGFormat, HALF], [RedFormat, UnsignedByteType]]);
  readonly moments = createTarget([[RedFormat, FULL], [RGFormat, FULL], [RGBAFormat, FULL]]);
  readonly quarterColour = createTarget([[RGBAFormat, HALF]]);
  readonly half = createTarget([[RedFormat, FULL], [RGBAFormat, HALF], [RGFormat, HALF], [RedFormat, UnsignedByteType]]);
  readonly fine = createTarget([[RedFormat, FULL], [RGBAFormat, HALF]], true);

  resize(width: number, height: number): void {
    this.fine.setSize(width, height);
    const halfW = Math.ceil(width / 2), halfH = Math.ceil(height / 2);
    const quarterW = Math.ceil(halfW / 2), quarterH = Math.ceil(halfH / 2);
    for (const buffer of [this.halfDepth, this.half]) buffer.setSize(halfW, halfH);
    for (const buffer of [this.quarterDepth, this.packet, this.moments, this.quarterColour]) buffer.setSize(quarterW, quarterH);
  }

  dispose(): void {
    for (const buffer of [this.halfDepth, this.quarterDepth, this.packet, this.moments, this.quarterColour, this.half, this.fine]) buffer.dispose();
  }
}

interface SmokeMomentBackend {
  readonly device?: { readonly features?: { has(name: string): boolean } };
}

export type SmokeMomentFeatureSource =
  | WebGPURenderer
  | {
      readonly backend?: SmokeMomentBackend;
      hasFeature?(feature: string): boolean;
    };

/** Mixed-resolution Hamburger moment accumulation requires FP32 render-target blending. */
export function supportsSmokeMoments(renderer: SmokeMomentFeatureSource): boolean {
  const feature = SMOKE_PIPELINE_CONFIG.webgpuFeatures.float32Blendable;
  const deviceFeatures = (renderer.backend as SmokeMomentBackend | undefined)?.device?.features;
  if (deviceFeatures) return deviceFeatures.has(feature);
  try {
    return typeof renderer.hasFeature === 'function' && renderer.hasFeature(feature);
  } catch {
    return false;
  }
}

type SmokeInputs = { clouds: Iterable<SmokeVolume>; noise: SmokeNoiseTextures | undefined };

function levelRect(rect: Vector4, width: number, height: number, fullWidth: number, fullHeight: number, out: Vector4) {
  return out.set(
    Math.floor(rect.x * width / fullWidth),
    Math.floor(rect.y * height / fullHeight),
    Math.ceil(rect.z * width / fullWidth),
    Math.ceil(rect.w * height / fullHeight),
  );
}

function toTopDownRect(bottomUp: Vector4, height: number, out: Vector4): Vector4 {
  return out.set(bottomUp.x, height - bottomUp.w, bottomUp.z, height - bottomUp.y);
}

/** Produces one smoke result in the existing transparent queue. Fire, HE and
 * unjournaled smoke still use the existing sprite and bloom materials. */
export class MixedResolutionSmoke {
  private readonly targets: SmokeTargets | null;
  private readonly atlas: SmokeAtlas;
  private readonly passScene = new Scene();
  private readonly quad = new BufferGeometry().setAttribute(
    'position',
    new Float32BufferAttribute([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], 3),
  ).setIndex([0, 1, 2, 0, 2, 3]);
  private readonly passMesh: Mesh<BufferGeometry, NodeMaterial>;
  private readonly depthMaterial: NodeMaterial;
  private rayMaterial!: NodeMaterial;
  private readonly momentMaterial: NodeMaterial;
  private readonly colourMaterial: NodeMaterial;
  private readonly halfMaterial: NodeMaterial;
  private fineMask!: NodeMaterial;
  private fineReray!: NodeMaterial;
  readonly composite: Mesh<BufferGeometry, NodeMaterial>;

  private readonly placeholders: (DataTexture | Data3DTexture)[];
  private readonly placeholderDepth: DataTexture;
  private readonly placeholderFloatRGBA: DataTexture;
  private readonly placeholderIntRed: DataTexture;
  private readonly placeholderByte3D: Data3DTexture;
  private readonly placeholderHalf3D: Data3DTexture;
  private readonly placeholderNoise3D: Data3DTexture;
  private readonly placeholderDither: DataTexture;

  private readonly sourceDepthNode;
  private readonly passClipRect = uniform(new Vector4(-1, -1, 1, 1));
  readonly compositeClipRect = uniform(new Vector4(-1, -1, 1, 1));
  private readonly fullRect = new Vector4();
  private readonly quarterRectScissor = new Vector4();
  private readonly halfRectScissor = new Vector4();
  private readonly quarterRectTopDown = uniform(new Vector4());
  private readonly halfRectTopDown = uniform(new Vector4());
  private readonly fullSize = uniform(new Vector2(1, 1));
  private readonly black = new Color(0);

  readonly cloudRecordsNode;
  readonly cloudTilesNode;
  private readonly tilesWide = uniform(0, 'int');
  private readonly historyAtlasNode;
  private readonly lightAtlasNode;
  private readonly invAtlasSize = uniform(new Vector3(1, 1, 1));
  private readonly noiseVolumeNode;
  private readonly noiseDitherNode;
  private readonly inverseProjection = uniform(new Matrix4());
  private readonly depthRange = uniform(new Vector2(...SMOKE_PIPELINE_CONFIG.defaultDepthRange));
  private readonly rayDepthNode;
  private readonly raySize = uniform(new Vector2(1, 1));
  private readonly halfDepthNode;
  private readonly halfSize = uniform(new Vector2(1, 1));
  private readonly fullDepthNode;

  private readonly sunDirection;
  private readonly sunColor;
  private readonly toneCurve;
  private readonly toneRange;
  private readonly mapOutputLinear = uniform(0);
  readonly actorProbesNode;
  private readonly probeOrigin;
  private readonly probeInvSize;
  private readonly probeHalfTexel;
  private readonly hasActorProbes = uniform(0);

  private readonly halfReproject: SmokeReprojectInputs;
  private readonly fullReproject: SmokeReprojectInputs;
  private readonly quarterCoverageNode;
  private readonly fineTauNode;
  private readonly fineColourNode;

  private readonly frustum = new Frustum();
  private readonly viewProjection = new Matrix4();
  private readonly bounds = new Box3();
  private readonly point = new Vector3();
  private records: DataTexture | null = null;
  private tiles: DataTexture | null = null;
  private tileCapacity = 1;
  private readonly tileLists: number[][] = [];

  constructor(
    private readonly renderer: WebGPURenderer,
    private readonly light: SmokeSceneLight,
    private readonly probes: MapActorProbeUniforms,
  ) {
    this.targets = supportsSmokeMoments(renderer) ? new SmokeTargets() : null;
    this.atlas = new SmokeAtlas(renderer);

    this.placeholderDepth = createPlaceholder2D(RedFormat, FloatType);
    this.placeholderFloatRGBA = createPlaceholder2D(RGBAFormat, FloatType);
    this.placeholderIntRed = createPlaceholder2D(RedIntegerFormat, IntType);
    this.placeholderByte3D = createPlaceholder3D(UnsignedByteType, RGBAFormat);
    this.placeholderHalf3D = createPlaceholder3D(HalfFloatType, RGBAFormat);
    this.placeholderNoise3D = createPlaceholder3D(UnsignedByteType, RGFormat);
    this.placeholderDither = createPlaceholder2D(RedFormat, UnsignedByteType);
    this.placeholders = [
      this.placeholderDepth,
      this.placeholderFloatRGBA,
      this.placeholderIntRed,
      this.placeholderByte3D,
      this.placeholderHalf3D,
      this.placeholderNoise3D,
      this.placeholderDither,
    ];

    this.sourceDepthNode = texture(this.placeholderDepth);
    this.cloudRecordsNode = texture(this.placeholderFloatRGBA);
    this.cloudTilesNode = texture(this.placeholderIntRed);
    this.historyAtlasNode = texture3D(this.placeholderByte3D);
    this.lightAtlasNode = texture3D(this.placeholderHalf3D);
    this.noiseVolumeNode = texture3D(this.placeholderNoise3D);
    this.noiseDitherNode = texture(this.placeholderDither);
    this.rayDepthNode = texture(this.placeholderDepth);
    this.halfDepthNode = texture(this.placeholderDepth);
    this.fullDepthNode = texture(this.placeholderDepth);

    this.sunDirection = uniform(light.sunDirection?.value ?? new Vector3(...SMOKE_PIPELINE_CONFIG.defaultSunDirection));
    this.sunColor = uniform(light.sunColor?.value ?? new Vector3(...SMOKE_PIPELINE_CONFIG.defaultSunColor));
    this.toneCurve = uniform(light.toneCurve?.value ?? new Vector4(...SMOKE_PIPELINE_CONFIG.defaultToneCurve));
    this.toneRange = uniform(light.toneRange?.value ?? new Vector4(...SMOKE_PIPELINE_CONFIG.defaultToneRange));
    this.actorProbesNode = texture3D(probes.actorProbes?.value ?? this.placeholderByte3D);
    this.probeOrigin = uniform(probes.probeOrigin?.value ?? new Vector3());
    this.probeInvSize = uniform(probes.probeInvSize?.value ?? new Vector3());
    this.probeHalfTexel = uniform(probes.probeHalfTexel?.value ?? new Vector3());

    const t = this.targets;
    const packetColorNode = texture(t?.packet.textures[0] ?? this.placeholderFloatRGBA);
    const packetBoundsNode = texture(t?.packet.textures[1] ?? this.placeholderFloatRGBA);
    this.quarterCoverageNode = texture(t?.packet.textures[2] ?? this.placeholderDither);
    const momentTauNode = texture(t?.moments.textures[0] ?? this.placeholderDepth);
    const momentLowerNode = texture(t?.moments.textures[1] ?? this.placeholderFloatRGBA);
    const momentUpperNode = texture(t?.moments.textures[2] ?? this.placeholderFloatRGBA);
    const quarterColourNode = texture(t?.quarterColour.texture ?? this.placeholderFloatRGBA);
    const quarterDepthNode = texture(t?.quarterDepth.texture ?? this.placeholderDepth);
    const halfDepthTargetNode = texture(t?.halfDepth.texture ?? this.placeholderDepth);
    const halfTauNode = texture(t?.half.textures[0] ?? this.placeholderDepth);
    const halfColourNode = texture(t?.half.textures[1] ?? this.placeholderFloatRGBA);
    const halfBoundsNode = texture(t?.half.textures[2] ?? this.placeholderFloatRGBA);
    const halfCoverageNode = texture(t?.half.textures[3] ?? this.placeholderDither);
    this.fineTauNode = texture(t?.fine.textures[0] ?? this.placeholderDepth);
    this.fineColourNode = texture(t?.fine.textures[1] ?? this.placeholderFloatRGBA);

    this.halfReproject = {
      coarseDepth: quarterDepthNode,
      quarterDepth: quarterDepthNode,
      coarseTau: momentTauNode,
      coarseColour: quarterColourNode,
      coarseBounds: packetBoundsNode,
      coarseCoverage: this.quarterCoverageNode,
      coarseRect: this.quarterRectTopDown,
    };
    this.fullReproject = {
      coarseDepth: halfDepthTargetNode,
      quarterDepth: quarterDepthNode,
      coarseTau: halfTauNode,
      coarseColour: halfColourNode,
      coarseBounds: halfBoundsNode,
      coarseCoverage: halfCoverageNode,
      coarseRect: this.halfRectTopDown,
    };

    this.depthMaterial = createSmokeDepthReductionMaterial(this.passClipRect, this.sourceDepthNode);
    this.momentMaterial = createSmokeMomentMaterial(this.passClipRect, packetColorNode, packetBoundsNode);
    this.colourMaterial = createSmokeColourMaterial(
      this.passClipRect,
      packetColorNode,
      packetBoundsNode,
      momentTauNode,
      momentLowerNode,
      momentUpperNode,
    );
    this.halfMaterial = createSmokeHalfMaterial(
      this.passClipRect,
      this.halfDepthNode,
      this.halfSize,
      this.depthRange,
      this.halfReproject,
    );

    this.composite = new Mesh(this.quad, this.depthMaterial);
    this.composite.visible = false;
    this.composite.frustumCulled = false;
    this.composite.renderOrder = SMOKE_PIPELINE_CONFIG.compositeRenderOrder;
    this.passMesh = new Mesh(this.quad, this.depthMaterial);
    this.passMesh.frustumCulled = false;
    this.passScene.add(this.passMesh);

    this.setCapacity(1);
    this.syncExternalUniforms();
  }

  /** Exposed shared actor-probe handles for callers and integration tests. */
  get probeBindings(): MapActorProbeUniforms {
    return this.probes;
  }

  /** Current packed cloud record texture (`RGBA32F`), or null before the first prepare. */
  get cloudRecordsTexture(): DataTexture | null {
    return this.records;
  }

  /** Current screen-tile index texture (`R32I`), or null before the first prepare. */
  get cloudTilesTexture(): DataTexture | null {
    return this.tiles;
  }

  private rayContext(capacity: number): SmokeRayContext {
    return {
      cloudRecords: this.cloudRecordsNode,
      cloudTiles: this.cloudTilesNode,
      tilesWide: this.tilesWide,
      fullSize: this.fullSize,
      inverseProjection: this.inverseProjection,
      historyAtlas: this.historyAtlasNode,
      lightAtlas: this.lightAtlasNode,
      invAtlasSize: this.invAtlasSize,
      smokeNoise: this.noiseVolumeNode,
      smokeDither: this.noiseDitherNode,
      sunDirection: this.sunDirection,
      sunColor: this.sunColor,
      toneCurve: this.toneCurve,
      toneRange: this.toneRange,
      mapOutputLinear: this.mapOutputLinear,
      actorProbes: this.actorProbesNode,
      probeOrigin: this.probeOrigin,
      probeInvSize: this.probeInvSize,
      probeHalfTexel: this.probeHalfTexel,
      hasActorProbes: this.hasActorProbes,
      tileCapacity: capacity,
    };
  }

  private setCapacity(capacity: number): void {
    this.tileCapacity = capacity;
    const oldRay = this.rayMaterial;
    const oldMask = this.fineMask;
    const oldReray = this.fineReray;
    const oldComposite = this.composite.material !== this.depthMaterial ? this.composite.material : null;

    const ctx = this.rayContext(capacity);
    this.rayMaterial = createSmokePacketMaterial(ctx, this.passClipRect, this.rayDepthNode, this.raySize, this.depthRange);
    this.fineMask = createSmokeEdgeMaskMaterial(
      ctx,
      this.passClipRect,
      this.fullDepthNode,
      this.fullSize,
      this.depthRange,
      this.fullReproject,
      this.quarterCoverageNode,
      this.quarterRectTopDown,
    );
    this.fineReray = createSmokeEdgeRayMaterial(ctx, this.passClipRect, this.fullDepthNode, this.fullSize, this.depthRange);
    this.composite.material = createSmokeCompositeMaterial(
      ctx,
      this.compositeClipRect,
      this.fullDepthNode,
      this.fullSize,
      this.depthRange,
      this.targets === null,
      this.fullReproject,
      this.fineTauNode,
      this.fineColourNode,
    );
    this.passMesh.material = this.rayMaterial;

    oldRay?.dispose();
    oldMask?.dispose();
    oldReray?.dispose();
    oldComposite?.dispose();
  }

  private syncExternalUniforms(): void {
    this.mapOutputLinear.value = this.light.mapOutputLinear?.value ? 1 : 0;
    if (this.light.sunDirection?.value) this.sunDirection.value.copy(this.light.sunDirection.value);
    if (this.light.sunColor?.value) this.sunColor.value.copy(this.light.sunColor.value);
    if (this.light.toneCurve?.value) this.toneCurve.value.copy(this.light.toneCurve.value);
    if (this.light.toneRange?.value) this.toneRange.value.copy(this.light.toneRange.value);

    const hasProbes = Boolean(this.probes.hasActorProbes?.value && this.probes.actorProbes?.value);
    this.hasActorProbes.value = hasProbes ? 1 : 0;
    this.actorProbesNode.value = this.probes.actorProbes?.value ?? this.placeholderByte3D;
    if (this.probes.probeOrigin?.value) this.probeOrigin.value.copy(this.probes.probeOrigin.value);
    if (this.probes.probeInvSize?.value) this.probeInvSize.value.copy(this.probes.probeInvSize.value);
    if (this.probes.probeHalfTexel?.value) this.probeHalfTexel.value.copy(this.probes.probeHalfTexel.value);
  }

  prepare(camera: PerspectiveCamera, inputs: SmokeInputs, depth: DepthTexture | null, width: number, height: number): void {
    this.composite.visible = false;
    if (!depth || !inputs.noise) {
      this.atlas.releaseClouds();
      return;
    }
    this.syncExternalUniforms();
    this.fullSize.value.set(width, height);
    this.fullRect.set(width, height, 0, 0);
    const { volumes, lists } = this.binClouds(camera, inputs.clouds, width, height);
    if (!volumes.length) {
      this.atlas.releaseClouds();
      return;
    }
    this.composite.visible = true;
    this.fullDepthNode.value = depth;
    this.depthRange.value.set(camera.near, camera.far);
    this.inverseProjection.value.copy(camera.projectionMatrixInverse);
    this.noiseVolumeNode.value = inputs.noise.volume ?? this.placeholderNoise3D;
    this.noiseDitherNode.value = inputs.noise.dither ?? this.placeholderDither;
    this.updateClouds(volumes, lists);
    this.compositeClipRect.value.copy(this.fullRect)
      .multiply(new Vector4(2 / width, 2 / height, 2 / width, 2 / height)).addScalar(-1);

    const t = this.targets;
    if (!t) return;
    t.resize(width, height);
    const qRect = levelRect(this.fullRect, t.packet.width, t.packet.height, width, height, this.quarterRectScissor);
    const hRect = levelRect(this.fullRect, t.half.width, t.half.height, width, height, this.halfRectScissor);
    toTopDownRect(qRect, t.packet.height, this.quarterRectTopDown.value);
    toTopDownRect(hRect, t.half.height, this.halfRectTopDown.value);
    this.rayDepthNode.value = t.quarterDepth.texture;
    this.raySize.value.set(t.packet.width, t.packet.height);
    this.halfDepthNode.value = t.halfDepth.texture;
    this.halfSize.value.set(t.half.width, t.half.height);
    this.renderLevels(camera, t, depth, qRect, hRect);
  }

  private renderLevels(camera: PerspectiveCamera, t: SmokeTargets, depth: DepthTexture, qRect: Vector4, hRect: Vector4): void {
    try {
      this.sourceDepthNode.value = depth;
      this.draw(camera, t.halfDepth, this.depthMaterial);
      this.sourceDepthNode.value = t.halfDepth.texture;
      this.draw(camera, t.quarterDepth, this.depthMaterial);
      this.draw(camera, t.packet, this.rayMaterial, qRect);
      this.draw(camera, t.moments, this.momentMaterial, qRect, this.black);
      this.draw(camera, t.quarterColour, this.colourMaterial, qRect);
      // Half resolution reconstructs the quarter packet. Depth exceptions
      // replace it only once, on the actual output pixel's ray.
      this.draw(camera, t.half, this.halfMaterial, hRect);
      this.draw(camera, t.fine, this.fineMask, this.fullRect, this.black, true);
      this.draw(camera, t.fine, this.fineReray, this.fullRect);
    } finally {
      this.renderer.setRenderTarget(null);
    }
  }

  private draw(
    camera: PerspectiveCamera,
    buffer: RenderTarget,
    shader: NodeMaterial,
    rect?: Vector4,
    clearColour?: Color,
    clearStencil = false,
  ): void {
    buffer.scissorTest = rect !== undefined;
    if (rect) buffer.scissor.set(rect.x, rect.y, rect.z - rect.x, rect.w - rect.y);
    this.renderer.setRenderTarget(buffer);
    if (clearColour) this.renderer.setClearColor(clearColour, 0);
    if (clearColour || clearStencil) {
      this.renderer.clear(Boolean(clearColour), false, clearStencil);
    }
    this.passMesh.material = shader;
    this.renderer.render(this.passScene, camera);
  }

  private binClouds(camera: PerspectiveCamera, clouds: Iterable<SmokeVolume>, width: number, height: number) {
    const columns = Math.ceil(width / SMOKE_TILE), rows = Math.ceil(height / SMOKE_TILE);
    this.tilesWide.value = columns;
    this.frustum.setFromProjectionMatrix(this.viewProjection.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
    const lists = this.tileLists;
    const tileCount = columns * rows;
    while (lists.length < tileCount) lists.push([]);
    lists.length = tileCount;
    for (const list of lists) list.length = 0;
    const binned: { volume: SmokeVolume; depth: number; left: number; bottom: number; right: number; top: number }[] = [];
    for (const volume of clouds) {
      if (!volume.object.visible) continue;
      const bounds = volume.depthBounds(this.bounds);
      if (!this.frustum.intersectsBox(bounds)) continue;
      const depth = bounds.getCenter(this.point).applyMatrix4(camera.matrixWorldInverse).z;
      let left = width, bottom = height, right = 0, top = 0;
      for (let i = 0; i < SMOKE_PIPELINE_CONFIG.aabbCorners; ++i) {
        const point = this.point.set(
          i & 1 ? bounds.max.x : bounds.min.x,
          i & 2 ? bounds.max.y : bounds.min.y,
          i & 4 ? bounds.max.z : bounds.min.z,
        ).applyMatrix4(camera.matrixWorldInverse);
        if (point.z >= -camera.near) {
          left = bottom = 0;
          right = width;
          top = height;
          break;
        }
        point.applyMatrix4(camera.projectionMatrix);
        const x = (point.x * 0.5 + 0.5) * width, y = (point.y * 0.5 + 0.5) * height;
        left = Math.min(left, x);
        bottom = Math.min(bottom, y);
        right = Math.max(right, x);
        top = Math.max(top, y);
      }
      const pad = SMOKE_PIPELINE_CONFIG.resolvePaddingPx;
      left = Math.max(0, Math.floor(left) - pad);
      bottom = Math.max(0, Math.floor(bottom) - pad);
      right = Math.min(width, Math.ceil(right) + pad);
      top = Math.min(height, Math.ceil(top) + pad);
      const rect = this.fullRect;
      rect.set(Math.min(rect.x, left), Math.min(rect.y, bottom), Math.max(rect.z, right), Math.max(rect.w, top));
      binned.push({ volume, depth, left, bottom, right, top });
    }
    // Canonicalize cloud records and tile lists back to front. The shared ray
    // still resolves individual intervals against opaque depth and integrates
    // overlapping extinction over the same segment.
    binned.sort((a, b) => a.depth - b.depth
      || (a.volume.replayId < b.volume.replayId ? -1 : Number(a.volume.replayId > b.volume.replayId)));
    const volumes = binned.map(({ volume, left, bottom, right, top }, id) => {
      for (let y = Math.floor(bottom / SMOKE_TILE); y < Math.ceil(top / SMOKE_TILE); ++y) {
        for (let x = Math.floor(left / SMOKE_TILE); x < Math.ceil(right / SMOKE_TILE); ++x) lists[y * columns + x]!.push(id);
      }
      return volume;
    });
    return { volumes, lists };
  }

  private updateClouds(volumes: readonly SmokeVolume[], lists: readonly number[][]): void {
    const { recordWidth, recordChannels, maxTileTextureWidth, tileIndexPairStride } = SMOKE_PIPELINE_CONFIG;
    const { history, light, locations } = this.atlas.update(volumes, this.invAtlasSize.value);
    if (history) this.historyAtlasNode.value = history;
    if (light) this.lightAtlasNode.value = light;
    if (!this.records || this.records.image.height < volumes.length) {
      this.records?.dispose();
      const rows = 2 ** Math.ceil(Math.log2(volumes.length));
      this.records = new DataTexture(new Float32Array(recordChannels * recordWidth * rows), recordWidth, rows, RGBAFormat, FloatType);
      this.records.minFilter = this.records.magFilter = NearestFilter;
      this.cloudRecordsNode.value = this.records;
    }
    const records = this.records.image.data as Float32Array;
    volumes.forEach((volume, id) => volume.writeRecord(records, recordChannels * recordWidth * id, locations[id]!));
    this.records.needsUpdate = true;

    let entries = tileIndexPairStride * lists.length;
    let capacity = 1;
    for (const list of lists) {
      entries += list.length;
      capacity = Math.max(capacity, list.length);
    }
    if (capacity > this.tileCapacity) this.setCapacity(2 ** Math.ceil(Math.log2(capacity)));
    const width = Math.min(maxTileTextureWidth, entries), height = Math.ceil(entries / width);
    if (!this.tiles || this.tiles.image.width * this.tiles.image.height < entries) {
      this.tiles?.dispose();
      this.tiles = new DataTexture(new Int32Array(width * height), width, height, RedIntegerFormat, IntType);
      this.tiles.minFilter = this.tiles.magFilter = NearestFilter;
      this.cloudTilesNode.value = this.tiles;
    }
    const data = this.tiles.image.data as Int32Array;
    let pointer = tileIndexPairStride * lists.length;
    lists.forEach((list, tile) => {
      data[tile * tileIndexPairStride] = pointer;
      data.set(list, pointer);
      pointer += list.length;
      data[tile * tileIndexPairStride + 1] = pointer;
    });
    this.tiles.needsUpdate = true;
  }

  /** All compiled TSL pass materials, exposed for WGSL compilation verification. */
  get passMaterials(): readonly NodeMaterial[] {
    return [
      this.depthMaterial,
      this.rayMaterial,
      this.momentMaterial,
      this.colourMaterial,
      this.halfMaterial,
      this.fineMask,
      this.fineReray,
      this.composite.material,
    ];
  }

  dispose(): void {
    this.composite.removeFromParent();
    this.targets?.dispose();
    this.atlas.dispose();
    this.records?.dispose();
    this.tiles?.dispose();
    for (const placeholder of this.placeholders) placeholder.dispose();
    this.quad.dispose();
    for (const shader of this.passMaterials) shader.dispose();
  }
}

export type { Texture };
