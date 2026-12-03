import {
  AddEquation, AlwaysStencilFunc, EqualStencilFunc, ReplaceStencilOp, BufferGeometry, Color, CustomBlending, DataTexture, Float32BufferAttribute, FloatType,
  Frustum, GLSL3, HalfFloatType, IntType, Matrix4, Mesh, NearestFilter, NoBlending, OneFactor,
  OneMinusSrcAlphaFactor, UnsignedByteType, RedFormat, RedIntegerFormat, RGFormat, RGBAFormat, Scene, ShaderMaterial,
  Vector2, Vector3, Vector4, WebGLRenderTarget, Box3, type DepthTexture, type IUniform,
  type PerspectiveCamera, type PixelFormat, type Texture, type WebGLRenderer,
} from 'three';

import type { MapActorProbeUniforms } from './mapActorProbes';
import { SmokeAtlas } from './smokeAtlas';
import { SMOKE_BULLET_LIMIT } from './smokeBulletChannels';
import type { SmokeNoiseTextures } from './smokeNoiseTexture';
import { SMOKE_TILE } from './smokeRayShader';
import {
  SMOKE_COLOUR_PASS, SMOKE_COMPOSITE, SMOKE_DEPTH_REDUCTION, SMOKE_EDGE_MASK, SMOKE_EDGE_RAY, SMOKE_HALF_PASS, SMOKE_MOMENT_PASS, SMOKE_PACKET_PASS, SMOKE_VERTEX,
} from './smokeResolveShader';
import type { SmokeSceneLight, SmokeVolume } from './smokeVolume';

const RECORD_WIDTH = 16 + 2 * SMOKE_BULLET_LIMIT;
const RESOLVE_PADDING = 8;
const HALF = HalfFloatType;
const FULL = FloatType;

type Plane = readonly [PixelFormat, typeof HALF | typeof FULL | typeof UnsignedByteType];

function target(planes: readonly Plane[], stencil = false): WebGLRenderTarget {
  const buffer = new WebGLRenderTarget(1, 1, { count: planes.length, depthBuffer: stencil, stencilBuffer: stencil,
    generateMipmaps: false, minFilter: NearestFilter, magFilter: NearestFilter });
  for (const [index, [format, type]] of planes.entries()) {
    buffer.textures[index]!.format = format;
    buffer.textures[index]!.type = type;
  }
  return buffer;
}

export class SmokeTargets {
  readonly halfDepth = target([[RedFormat, FULL]]);
  readonly quarterDepth = target([[RedFormat, FULL]]);
  readonly packet = target([[RGBAFormat, HALF], [RGFormat, HALF], [RedFormat, UnsignedByteType]]);
  readonly moments = target([[RedFormat, FULL], [RGFormat, FULL], [RGBAFormat, FULL]]);
  readonly quarterColour = target([[RGBAFormat, HALF]]);
  readonly half = target([[RedFormat, FULL], [RGBAFormat, HALF], [RGFormat, HALF], [RedFormat, UnsignedByteType]]);
  readonly fine = target([[RedFormat, FULL], [RGBAFormat, HALF]], true);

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

export function supportsSmokeMoments(extensions: Pick<WebGLRenderer['extensions'], 'has'>): boolean {
  return extensions.has('EXT_color_buffer_float') && extensions.has('EXT_float_blend');
}

type SmokeInputs = { clouds: Iterable<SmokeVolume>; noise: SmokeNoiseTextures | undefined };
type Uniforms = Record<string, IUniform>;

function material(fragmentShader: string, uniforms: Uniforms): ShaderMaterial {
  return new ShaderMaterial({ vertexShader: SMOKE_VERTEX, fragmentShader, uniforms, glslVersion: GLSL3,
    depthWrite: false, depthTest: false, blending: NoBlending });
}

function textureUniform() { return { value: null as Texture | null }; }
function levelRect(rect: Vector4, width: number, height: number, fullWidth: number, fullHeight: number, out: Vector4) {
  return out.set(Math.floor(rect.x * width / fullWidth), Math.floor(rect.y * height / fullHeight),
    Math.ceil(rect.z * width / fullWidth), Math.ceil(rect.w * height / fullHeight));
}

/** Produces one smoke result in the existing transparent queue. Fire, HE and
 * unjournaled smoke still use the existing sprite and bloom materials. */
export class MixedResolutionSmoke {
  private readonly targets: SmokeTargets | null;
  private readonly atlas: SmokeAtlas;
  private readonly passScene = new Scene();
  private readonly quad = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0], 3)).setIndex([0, 1, 2, 0, 2, 3]);
  private readonly passMesh: Mesh<BufferGeometry, ShaderMaterial>;
  private readonly depthMaterial: ShaderMaterial;
  private readonly rayMaterial: ShaderMaterial;
  private readonly momentMaterial: ShaderMaterial;
  private readonly colourMaterial: ShaderMaterial;
  private readonly halfMaterial: ShaderMaterial;
  private readonly fineMask: ShaderMaterial;
  private readonly fineReray: ShaderMaterial;
  readonly composite: Mesh<BufferGeometry, ShaderMaterial>;
  private readonly sourceDepth = textureUniform();
  private readonly clipRect = { value: new Vector4(-1, -1, 1, 1) };
  private readonly fullRect = new Vector4();
  private readonly quarterRect = { value: new Vector4() };
  private readonly halfRect = new Vector4();
  private readonly fullSize = { value: new Vector2() };
  private readonly outputOrigin = { value: new Vector2() };
  private readonly viewport = new Vector4();
  private readonly black = new Color(0);
  private readonly cloudRecords = textureUniform();
  private readonly cloudTiles = textureUniform();
  private readonly tilesWide = { value: 0 };
  private readonly historyAtlas = textureUniform();
  private readonly lightAtlas = textureUniform();
  private readonly invAtlasSize = { value: new Vector3() };
  private readonly noiseVolume = textureUniform();
  private readonly noiseDither = textureUniform();
  private readonly inverseProjection = { value: new Matrix4() };
  private readonly depthRange = { value: new Vector2() };
  private readonly rayDepth = textureUniform();
  private readonly raySize = { value: new Vector2() };
  private readonly halfDepth = textureUniform();
  private readonly halfSize = { value: new Vector2() };
  private readonly fullDepth = textureUniform();
  private readonly frustum = new Frustum();
  private readonly viewProjection = new Matrix4();
  private readonly bounds = new Box3();
  private readonly point = new Vector3();
  private records: DataTexture | null = null;
  private tiles: DataTexture | null = null;
  private tileCapacity = 1;
  private readonly tileLists: number[][] = [];

  constructor(private readonly renderer: WebGLRenderer, light: SmokeSceneLight, probes: MapActorProbeUniforms) {
    this.targets = supportsSmokeMoments(renderer.extensions) ? new SmokeTargets() : null;
    this.atlas = new SmokeAtlas(renderer);
    const common = { ...light, ...probes, clipRect: this.clipRect, cloudRecords: this.cloudRecords, cloudTiles: this.cloudTiles,
      tilesWide: this.tilesWide, fullSize: this.fullSize, outputOrigin: this.outputOrigin, inverseProjection: this.inverseProjection,
      historyAtlas: this.historyAtlas, lightAtlas: this.lightAtlas, invAtlasSize: this.invAtlasSize,
      smokeNoise: this.noiseVolume, smokeDither: this.noiseDither, depthRange: this.depthRange };
    const t = this.targets;
    this.rayMaterial = material(SMOKE_PACKET_PASS, { ...common, sceneDepth: this.rayDepth, levelSize: this.raySize });
    this.depthMaterial = material(SMOKE_DEPTH_REDUCTION, { clipRect: this.clipRect, sourceDepth: this.sourceDepth });
    const packet = { clipRect: this.clipRect,
      rayPacket: { value: t?.packet.textures[0] }, rayBounds: { value: t?.packet.textures[1] } };
    this.momentMaterial = material(SMOKE_MOMENT_PASS, packet);
    this.colourMaterial = material(SMOKE_COLOUR_PASS, { ...packet,
      opticalDepth: { value: t?.moments.textures[0] }, lowerMoments: { value: t?.moments.textures[1] },
      upperMoments: { value: t?.moments.textures[2] } });
    this.momentMaterial.setValues({ blending: CustomBlending, blendEquation: AddEquation, blendSrc: OneFactor, blendDst: OneFactor });
    const halfInputs = { ...common, sceneDepth: this.halfDepth, levelSize: this.halfSize,
      coarseDepth: { value: t?.quarterDepth.texture }, coarseTau: { value: t?.moments.textures[0] },
      coarseColour: { value: t?.quarterColour.texture }, coarseBounds: { value: t?.packet.textures[1] },
      coarseCoverage: { value: t?.packet.textures[2] }, coarseRect: this.quarterRect };
    const fullInputs = { ...common, clipRect: this.clipRect, sceneDepth: this.fullDepth,
      levelSize: this.fullSize, coarseDepth: { value: t?.halfDepth.texture }, quarterDepth: { value: t?.quarterDepth.texture },
      quarterCoverage: { value: t?.packet.textures[2] }, quarterRect: this.quarterRect, coarseRect: { value: this.halfRect },
      coarseTau: { value: t?.half.textures[0] }, coarseColour: { value: t?.half.textures[1] }, coarseBounds: { value: t?.half.textures[2] },
      coarseCoverage: { value: t?.half.textures[3] } };
    this.halfMaterial = material(SMOKE_HALF_PASS, halfInputs);
    this.fineMask = material(SMOKE_EDGE_MASK, fullInputs);
    this.fineReray = material(SMOKE_EDGE_RAY, fullInputs);
    this.fineMask.setValues({ colorWrite: false, stencilWrite: true, stencilFunc: AlwaysStencilFunc,
      stencilRef: 1, stencilZPass: ReplaceStencilOp });
    this.fineReray.setValues({ stencilWrite: true, stencilFunc: EqualStencilFunc, stencilRef: 1, stencilWriteMask: 0 });
    this.passMesh = new Mesh(this.quad, this.rayMaterial);
    this.passMesh.frustumCulled = false;
    this.passScene.add(this.passMesh);

    const composite = material(SMOKE_COMPOSITE, { ...fullInputs, clipRect: { value: new Vector4() },
      fineTau: { value: t?.fine.textures[0] }, fineColour: { value: t?.fine.textures[1] } });
    composite.setValues({ transparent: true, premultipliedAlpha: true, blending: CustomBlending,
      blendEquation: AddEquation, blendSrc: OneFactor, blendDst: OneMinusSrcAlphaFactor });
    this.composite = new Mesh(this.quad, composite);
    this.composite.visible = false;
    this.composite.frustumCulled = false;
    this.composite.renderOrder = 31;
    this.composite.onBeforeRender = (renderer) => {
      renderer.getCurrentViewport(this.viewport);
      this.outputOrigin.value.set(this.viewport.x, this.viewport.y);
    };
    this.setCapacity(1);
  }

  private setCapacity(capacity: number): void {
    this.tileCapacity = capacity;
    for (const shader of [this.rayMaterial, this.fineMask, this.fineReray, this.composite.material]) {
      shader.defines = { SMOKE_TILE_CAPACITY: capacity };
      if (!this.targets && shader === this.composite.material) shader.defines['SMOKE_DIRECT'] = 1;
      shader.needsUpdate = true;
    }
  }

  prepare(camera: PerspectiveCamera, inputs: SmokeInputs, depth: DepthTexture | null, width: number, height: number): void {
    this.composite.visible = false;
    if (!depth || !inputs.noise) {
      this.atlas.releaseClouds();
      return;
    }
    this.fullSize.value.set(width, height);
    this.fullRect.set(width, height, 0, 0);
    const { volumes, lists } = this.binClouds(camera, inputs.clouds, width, height);
    if (!volumes.length) {
      this.atlas.releaseClouds();
      return;
    }
    this.composite.visible = true;
    this.fullDepth.value = depth;
    this.depthRange.value.set(camera.near, camera.far);
    this.inverseProjection.value.copy(camera.projectionMatrixInverse);
    this.noiseVolume.value = inputs.noise.volume;
    this.noiseDither.value = inputs.noise.dither;
    this.updateClouds(volumes, lists);
    this.composite.material.uniforms['clipRect']!.value.copy(this.fullRect)
      .multiply(new Vector4(2 / width, 2 / height, 2 / width, 2 / height)).addScalar(-1);

    const t = this.targets;
    if (!t) return;
    t.resize(width, height);
    const qRect = levelRect(this.fullRect, t.packet.width, t.packet.height, width, height, this.quarterRect.value);
    const hRect = levelRect(this.fullRect, t.half.width, t.half.height, width, height, this.halfRect);
    this.rayDepth.value = t.quarterDepth.texture;
    this.raySize.value.set(t.packet.width, t.packet.height);
    this.halfDepth.value = t.halfDepth.texture;
    this.halfSize.value.set(t.half.width, t.half.height);
    this.renderLevels(camera, t, depth, qRect, hRect);
  }

  private renderLevels(camera: PerspectiveCamera, t: SmokeTargets, depth: DepthTexture, qRect: Vector4, hRect: Vector4): void {
    try {
      this.sourceDepth.value = depth;
      this.draw(camera, t.halfDepth, this.depthMaterial);
      this.sourceDepth.value = t.halfDepth.texture;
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

  private draw(camera: PerspectiveCamera, buffer: WebGLRenderTarget, shader: ShaderMaterial, rect?: Vector4, clearColour?: Color, clearStencil = false): void {
    buffer.scissorTest = rect !== undefined;
    if (rect) buffer.scissor.set(rect.x, rect.y, rect.z - rect.x, rect.w - rect.y);
    this.renderer.setRenderTarget(buffer);
    if (clearColour) this.renderer.setClearColor(clearColour, 0);
    if (clearColour || clearStencil) {
      // The preceding pass may have left colour/stencil writes masked.
      const { buffers } = this.renderer.state;
      buffers.color.setMask(true);
      buffers.stencil.setMask(0xff);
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
      for (let i = 0; i < 8; ++i) {
        const point = this.point.set(i & 1 ? bounds.max.x : bounds.min.x,
          i & 2 ? bounds.max.y : bounds.min.y, i & 4 ? bounds.max.z : bounds.min.z).applyMatrix4(camera.matrixWorldInverse);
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
      left = Math.max(0, Math.floor(left) - RESOLVE_PADDING);
      bottom = Math.max(0, Math.floor(bottom) - RESOLVE_PADDING);
      right = Math.min(width, Math.ceil(right) + RESOLVE_PADDING);
      top = Math.min(height, Math.ceil(top) + RESOLVE_PADDING);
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
    const { history, light, locations } = this.atlas.update(volumes, this.invAtlasSize.value);
    this.historyAtlas.value = history;
    this.lightAtlas.value = light;
    if (!this.records || this.records.image.height < volumes.length) {
      this.records?.dispose();
      const rows = 2 ** Math.ceil(Math.log2(volumes.length));
      this.records = new DataTexture(new Float32Array(4 * RECORD_WIDTH * rows), RECORD_WIDTH, rows, RGBAFormat, FloatType);
      this.cloudRecords.value = this.records;
    }
    const records = this.records.image.data as Float32Array;
    volumes.forEach((volume, id) => volume.writeRecord(records, 4 * RECORD_WIDTH * id, locations[id]!));
    this.records.needsUpdate = true;

    let entries = 2 * lists.length;
    let capacity = 1;
    for (const list of lists) {
      entries += list.length;
      capacity = Math.max(capacity, list.length);
    }
    if (capacity > this.tileCapacity) this.setCapacity(2 ** Math.ceil(Math.log2(capacity)));
    const width = Math.min(1024, entries), height = Math.ceil(entries / width);
    if (!this.tiles || this.tiles.image.width * this.tiles.image.height < entries) {
      this.tiles?.dispose();
      this.tiles = new DataTexture(new Int32Array(width * height), width, height, RedIntegerFormat, IntType);
      this.cloudTiles.value = this.tiles;
    }
    const data = this.tiles.image.data as Int32Array;
    let pointer = 2 * lists.length;
    lists.forEach((list, tile) => {
      data[tile * 2] = pointer;
      data.set(list, pointer);
      pointer += list.length;
      data[tile * 2 + 1] = pointer;
    });
    this.tiles.needsUpdate = true;
  }

  dispose(): void {
    this.composite.removeFromParent();
    this.targets?.dispose();
    this.atlas.dispose();
    this.records?.dispose();
    this.tiles?.dispose();
    this.quad.dispose();
    for (const shader of [this.rayMaterial, this.depthMaterial, this.momentMaterial, this.colourMaterial, this.halfMaterial,
      this.fineMask, this.fineReray, this.composite.material]) {
      shader.dispose();
    }
  }
}
