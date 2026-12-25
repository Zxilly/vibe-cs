import {
  Box3, BundleGroup, ClampToEdgeWrapping, DataTexture, DataUtils, EquirectangularReflectionMapping,
  Group, HalfFloatType, LinearFilter, LinearMipmapLinearFilter, LoadingManager, Mesh,
  MeshStandardMaterial, MeshStandardNodeMaterial, RGBAFormat, RepeatWrapping,
  Texture, TextureLoader, Vector3, Vector4, type PerspectiveCamera,
} from 'three/webgpu';
import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';
import { GLTFLoader, type GLTF } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import type { MapLighting, MapLoadProgress, MapManifest, MapManifestEntry, RenderQuality, Vec3, Vec3Tuple } from '../types/sandbox';
import { ALL_HEIGHTS, lowerFootprint, type FloorRange, type MapFloor } from './floors';
import { exteriorPanels } from './exteriorPanels';
import { FloorGeometry } from './floorGeometry';
import { MapEffects } from './MapEffects';
import { createColorLut } from './shaders/vpost';
import { detailTextures, type DetailSlot, type DetailSlots, type TextureView } from './detailTextures';
import { SurfaceStream, type SurfaceSlots } from './surfaceStream';
import { DEFAULT_QUALITY, TIERS, TRANSLUCENT_LAYER } from './quality';
import { MAP_WIDTH, MapTransform } from './coords';
import { disposeTree } from './resources';
import { createPlaceholder } from './tabletop';
import { createDioramaCutUniforms, FALLBACK_NAV_MASK, UNBOUNDED_Z } from './shaders/dioramaCut';
import {
  attachSource2DetailMaps, createSource2MapMaterial, detachSource2DetailMaps,
  type Source2Surface,
} from './shaders/source2Map';

type MapEntry = MapManifestEntry & { coordSystem?: string };

const MAP_ASSET_BASE = (import.meta.env.VITE_MAP_ASSET_BASE_URL || '').replace(/\/$/, '');
const MAP_CACHE_NAME = 'watch3d-maps-v1';
const PLAYABLE_FIT_PAD = 320;

let mapCachePromise: Promise<Cache | undefined> | undefined;
function openMapCache(): Promise<Cache | undefined> {
  if (!mapCachePromise) {
    mapCachePromise = typeof caches !== 'undefined'
      ? caches.open(MAP_CACHE_NAME).catch(() => undefined)
      : Promise.resolve(undefined);
  }
  return mapCachePromise;
}

function resolveMapAssetUrl(pathOrUrl: string): string {
  if (/^https?:\/\//i.test(pathOrUrl)) return pathOrUrl;
  const normalized = pathOrUrl.startsWith('/') ? pathOrUrl : `/${pathOrUrl}`;
  return MAP_ASSET_BASE ? `${MAP_ASSET_BASE}${normalized}` : normalized;
}

async function lookupMap(id: string, signal: AbortSignal): Promise<MapEntry | undefined> {
  const response = await fetch(resolveMapAssetUrl('/maps/manifest.json'), { signal });
  if (!response.ok) return;
  const manifest: Partial<MapManifest> = await response.json();
  const entry = manifest.maps?.find((map) => map.id === id);
  if (entry) {
    const versioned = (path: string) => {
      const url = new URL(resolveMapAssetUrl(path), window.location.href);
      url.searchParams.set('scene', entry.sceneRevision);
      return url.href;
    };
    return {
      ...entry,
      glbUrl: versioned(entry.glbUrl),
      navMaskUrl: entry.navMaskUrl ? versioned(entry.navMaskUrl) : undefined,
      coordSystem: manifest.coordSystem,
    };
  }
}

async function fetchBufferWithProgress(
  url: string,
  signal: AbortSignal,
  onDelta: (deltaBytes: number) => void,
): Promise<ArrayBuffer> {
  // Keep the revision in Cache Storage, but preserve the .glbuf suffix on
  // the wire. Some download managers intercept suffixed URLs with HTTP 204.
  const network = new URL(url);
  const versioned = network.pathname.endsWith('.glbuf') && network.searchParams.has('scene');
  if (versioned) network.searchParams.delete('scene');
  const res = await fetch(network, { signal, cache: versioned ? 'no-cache' : 'default' });
  if (!res.ok || res.status === 204) throw new Error(`HTTP ${res.status} for ${url}`);
  const reader = res.body?.getReader();
  if (!reader) {
    const buf = await res.arrayBuffer();
    onDelta(buf.byteLength);
    return buf;
  }
  const chunks: Uint8Array[] = [];
  let received = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (value) {
      chunks.push(value);
      received += value.byteLength;
      onDelta(value.byteLength);
    }
  }
  const merged = new Uint8Array(received);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged.buffer;
}

async function fetchCachedBuffer(
  url: string,
  signal: AbortSignal,
  onDelta?: (deltaBytes: number) => void,
  contentType = 'application/octet-stream',
): Promise<ArrayBuffer> {
  const cache = await openMapCache();
  signal.throwIfAborted();
  if (cache) {
    try {
      const hit = await cache.match(url);
      if (hit && hit.ok) {
        const buf = await hit.arrayBuffer();
        signal.throwIfAborted();
        if (buf.byteLength > 0) {
          onDelta?.(buf.byteLength);
          return buf;
        }
      }
    } catch {
      // Ignore cache read errors and fall through to network.
    }
  }
  const buf = await fetchBufferWithProgress(url, signal, onDelta ?? (() => {}));
  if (cache && buf.byteLength > 0) {
    void cache.put(
      url,
      new Response(buf, {
        headers: { 'Content-Type': contentType, 'Cache-Control': 'public, max-age=31536000, immutable' },
      }),
    ).catch(() => {});
  }
  return buf;
}

async function loadNavMask(url: string, signal: AbortSignal): Promise<Texture | undefined> {
  try {
    const buf = await fetchCachedBuffer(url, signal, undefined, 'image/png');
    signal.throwIfAborted();
    const objUrl = URL.createObjectURL(new Blob([buf], { type: 'image/png' }));
    try {
      const tex = await new TextureLoader().loadAsync(objUrl);
      tex.flipY = false;
      tex.wrapS = ClampToEdgeWrapping;
      tex.wrapT = ClampToEdgeWrapping;
      tex.minFilter = LinearFilter;
      tex.magFilter = LinearFilter;
      tex.generateMipmaps = false;
      tex.needsUpdate = true;
      return tex;
    } finally {
      URL.revokeObjectURL(objUrl);
    }
  } catch {
    return undefined;
  }
}

function boxFromTuplePair(min?: Vec3Tuple, max?: Vec3Tuple): Box3 | undefined {
  if (!min || !max) return;
  if (max[0] > min[0] && max[1] > min[1] && Number.isFinite(min[2]) && Number.isFinite(max[2])) {
    return new Box3(new Vector3(min[0], min[1], min[2]), new Vector3(max[0], max[1], max[2]));
  }
}

function previewTransform(entry?: MapEntry) {
  const box = boxFromTuplePair(entry?.playableBoundsMin, entry?.playableBoundsMax)
    ?? boxFromTuplePair(entry?.boundsMin, entry?.boundsMax);
  if (box) return new MapTransform(box, entry?.coordSystem !== 'three-yup');
  return new MapTransform(new Box3(new Vector3(-3072, -3072, -128), new Vector3(3072, 3072, 640)), true);
}

function fitMap(gltf: GLTF, entry?: MapEntry) {
  const fullBounds = new Box3().setFromObject(gltf.scene);
  const size = fullBounds.getSize(new Vector3());
  const coords: unknown = entry?.coordSystem ?? gltf.scene.userData.coordSystem
    ?? gltf.userData.coordSystem ?? gltf.asset.extras?.coordSystem;
  const zUp = coords == null ? size.z < size.y : coords === 'source2-zup';
  const playable = zUp ? boxFromTuplePair(entry?.playableBoundsMin, entry?.playableBoundsMax) : undefined;
  const fitBounds = playable
    ? new Box3(
      new Vector3(playable.min.x - PLAYABLE_FIT_PAD, playable.min.y - PLAYABLE_FIT_PAD, Math.min(playable.min.z, fullBounds.min.z)),
      new Vector3(playable.max.x + PLAYABLE_FIT_PAD, playable.max.y + PLAYABLE_FIT_PAD, Math.max(playable.max.z, fullBounds.max.z)),
    )
    : fullBounds;
  return new MapTransform(fitBounds, zUp, 1);
}

interface Environment {
  bufferView: number;
  size: number;
  yaw: number;
  probe?: boolean;
}

function environmentMap({ size, probe, yaw }: Environment, buffer: ArrayBuffer) {
  const cube = new Float32Array(buffer);
  const packed = new Uint32Array(buffer);
  const texel = (v: number) => Math.min(size - 1, Math.floor((v * 0.5 + 0.5) * size));
  const width = 256, height = 128;
  const data = new Uint16Array(width * height * 4);
  for (let row = 0; row < height; row++) {
    const latitude = Math.PI * ((row + 0.5) / height - 0.5);
    const z = Math.sin(latitude), radius = Math.cos(latitude);
    for (let col = 0; col < width; col++) {
      const angle = ((col + 0.5) / width - 0.5) * Math.PI * 2 + yaw;
      const x = radius * Math.cos(angle), y = -radius * Math.sin(angle);
      const dst = (row * width + col) * 4;
      if (probe) {
        const sum = Math.abs(x) + Math.abs(y) + Math.abs(z);
        const u = z < 0 ? (1 - Math.abs(y) / sum) * Math.sign(x) : x / sum;
        const v = z < 0 ? (1 - Math.abs(x) / sum) * Math.sign(y) : y / sum;
        const word = packed[texel(v * 0.75) * size + texel(u * 0.75)];
        const scale = 2 ** ((word >>> 27) - 24);
        for (let c = 0; c < 3; c++) data[dst + c] = DataUtils.toHalfFloat(((word >>> (c * 9)) & 511) * scale);
      } else {
        const major = Math.max(Math.abs(x), Math.abs(y), Math.abs(z));
        const [face, u, v] = major === Math.abs(x) ? [x > 0 ? 0 : 1, x > 0 ? -z : z, -y]
          : major === Math.abs(y) ? [y > 0 ? 2 : 3, x, y > 0 ? z : -z] : [z > 0 ? 4 : 5, z > 0 ? x : -x, -y];
        const src = ((face * size + texel(v / major)) * size + texel(u / major)) * 4;
        for (let c = 0; c < 3; c++) data[dst + c] = DataUtils.toHalfFloat(Math.min(65504, cube[src + c]));
      }
      data[dst + 3] = 0x3c00;
    }
  }
  const map = new DataTexture(data, width, height, RGBAFormat, HalfFloatType);
  map.mapping = EquirectangularReflectionMapping;
  map.generateMipmaps = true;
  map.minFilter = LinearMipmapLinearFilter;
  map.magFilter = LinearFilter;
  map.needsUpdate = true;
  return map;
}

function buildDioramaBase(transform: MapTransform, entry?: MapEntry): Mesh {
  const pMin = entry?.playableBoundsMin ?? entry?.boundsMin;
  const pMax = entry?.playableBoundsMax ?? entry?.boundsMax;
  const minPt = pMin
    ? transform.source2ToSandbox({ x: pMin[0], y: pMin[1], z: pMin[2] })
    : new Vector3(-MAP_WIDTH / 2, 0.02, -MAP_WIDTH / 2);
  const maxPt = pMax
    ? transform.source2ToSandbox({ x: pMax[0], y: pMax[1], z: pMax[2] })
    : new Vector3(MAP_WIDTH / 2, 0.02, MAP_WIDTH / 2);

  const width = Math.max(4.5, Math.abs(maxPt.x - minPt.x) + PLAYABLE_FIT_PAD * 2 * transform.scale);
  const depth = Math.max(4.5, Math.abs(maxPt.z - minPt.z) + PLAYABLE_FIT_PAD * 2 * transform.scale);
  const cx = (minPt.x + maxPt.x) * 0.5;
  const cz = (minPt.z + maxPt.z) * 0.5;
  // Leave room for the walk mesh's bias above the actual floor (e.g. Nuke B).
  const topY = Math.max(0.02, Math.min(minPt.y, maxPt.y) - 24 * transform.scale);
  const height = Math.max(0.14, topY + 0.08);

  const slab = new Mesh(
    new RoundedBoxGeometry(width, height, depth, 2, 0.045),
    new MeshStandardMaterial({ color: 0x181a20, roughness: 1 }),
  );
  slab.position.set(cx, topY - height * 0.5, cz);
  slab.receiveShadow = true;
  slab.castShadow = false;
  return slab;
}

function tune(textures: Texture[], anisotropy: number) {
  textures.forEach(texture => {
    // The remaining built-in Three material samplers use static UVs too.
    if (texture.matrixAutoUpdate) {
      texture.updateMatrix();
      texture.matrixAutoUpdate = false;
    }
    if (texture.anisotropy === anisotropy) return;
    texture.anisotropy = anisotropy;
    texture.needsUpdate = true;
  });
}

class MapDetail {
  readonly materials = new Map<MeshStandardNodeMaterial, SurfaceSlots>();
  private stream?: SurfaceStream;
  private near = false;
  private readonly views: Map<number, TextureView>;
  private readonly url: URL;
  private readonly capture: Environment;
  private readonly environmentView: TextureView;
  private readonly directional: number | null;
  private textures: Texture[] = [];
  private request?: AbortController;
  private anisotropy = 1;

  constructor(gltf: GLTF, slots: DetailSlots[], base: string, private readonly effects: MapEffects) {
    const json = gltf.parser.json;
    const { environment } = json.scenes[0].extras;
    const { directional, views } = detailTextures(json, slots);
    this.directional = directional;
    this.views = views;
    this.capture = environment;
    this.environmentView = json.bufferViews[environment.bufferView];
    this.url = new URL(json.buffers[json.bufferViews[environment.bufferView].buffer].uri, base);
    this.url.search = new URL(base).search;
  }

  async update(quality: RenderQuality, anisotropy: number) {
    this.stream?.dispose();
    this.stream = undefined;
    this.near = false;
    this.anisotropy = anisotropy;
    if (quality === 'low') return this.release();
    if (this.textures.length) return tune(this.textures, anisotropy);
    if (this.request) return;
    const request = this.request = new AbortController();
    const { signal } = request;
    const textures: Texture[] = [];
    try {
      const buffer = await fetchCachedBuffer(this.url.href, signal);
      signal.throwIfAborted();
      const images = new Map<number, Texture>();
      const results = await Promise.allSettled(Array.from(this.views, async ([i, view]) => {
        const data = new Uint8Array(buffer, view.byteOffset, view.byteLength);
        const image = await createImageBitmap(new Blob([data], { type: 'image/png' }), {
          colorSpaceConversion: 'none', premultiplyAlpha: 'none',
        });
        const texture = new Texture(image);
        texture.flipY = false;
        if (i === this.directional) {
          texture.minFilter = LinearFilter;
          texture.generateMipmaps = false;
        }
        else texture.wrapS = texture.wrapT = RepeatWrapping;
        texture.needsUpdate = true;
        textures.push(texture);
        images.set(i, texture);
      }));
      signal.throwIfAborted();
      const failed = results.filter(r => r.status === 'rejected');
      if (failed.length) console.warn('Missing map detail images', failed.length, failed[0].reason);
      const { byteOffset, byteLength } = this.environmentView;
      const env = environmentMap(this.capture, buffer.slice(byteOffset, byteOffset + byteLength));
      textures.push(env);
      const channel = (slot?: DetailSlot) => {
        if (!slot) return null;
        const texture = images.get(slot.index);
        if (!texture) return null;
        if (!slot.texCoord) return texture;
        const clone = texture.clone();
        clone.channel = slot.texCoord;
        textures.push(clone);
        return clone;
      };
      for (const [material, slots] of this.materials) {
        attachSource2DetailMaps(material, channel(slots.normalTexture), channel(slots.occlusionTexture));
      }
      this.effects.setDirectionMap(this.directional === null ? null : images.get(this.directional) ?? null);
      this.effects.sky = env;
      tune(textures, this.anisotropy);
      this.textures = textures;
    } catch (error) {
      disposeTextures(textures);
      if (!signal.aborted) console.warn('Unable to load map detail textures', error);
    } finally {
      if (this.request === request) this.request = undefined;
    }
  }

  streamSurfaces(now: number, camera: PerspectiveCamera, transform: MapTransform, height: number,
    range: FloorRange, clip: Vector4, budget: number) {
    if (!budget) {
      if (this.near) this.stream?.pause();
      this.near = false;
      return false;
    }
    if (this.request) return false;
    this.near = true;
    this.stream ??= new SurfaceStream(this.url, this.materials, fetchCachedBuffer);
    return this.stream.update(now, camera, transform, height, range, clip, budget);
  }

  release() {
    this.stream?.dispose();
    this.stream = undefined;
    this.request?.abort();
    this.request = undefined;
    this.effects.setDirectionMap(null);
    this.effects.sky = null;
    for (const material of this.materials.keys()) {
      detachSource2DetailMaps(material);
    }
    disposeTextures(this.textures);
    this.textures = [];
  }
}

function disposeTextures(textures: Texture[]) {
  for (const texture of textures) {
    if (!texture) continue;
    if (texture.image instanceof ImageBitmap) texture.image.close();
    texture.dispose();
  }
}

function disposeMap(scenes: Group[], textures: Texture[]) {
  disposeTree(...scenes);
  disposeTextures(textures);
}

export class MapSandbox {
  readonly effects = new MapEffects();
  private detail?: MapDetail;
  private quality: RenderQuality = DEFAULT_QUALITY;
  private anisotropy = 1;
  lighting?: MapLighting;
  colorLut?: ReturnType<typeof createColorLut>;
  readonly root = new Group();
  mapTransform = previewTransform();
  private readonly placeholder = createPlaceholder();
  private readonly model = new Group();
  private textures: Texture[] = [];
  private readonly diorama = createDioramaCutUniforms();
  private floorGeometry = new FloorGeometry();
  private floorRange = ALL_HEIGHTS;
  private readonly fullClip = new Vector4();
  private lowerClip?: Vector4;
  private opaque?: { parent: Group; meshes: Mesh[]; bundle: BundleGroup; lights: number };
  private navMaskTexture?: Texture;
  private scenes: Group[] = [];
  private baseSlab?: Mesh;
  private request?: AbortController;
  private selected?: string;
  private pending?: Promise<void>;

  constructor(
    private readonly onProgress?: (progress: MapLoadProgress | null) => void,
    private readonly onMapReady?: () => void,
    private readonly onFloors?: (floors: MapFloor[]) => void,
  ) {
    this.model.matrixAutoUpdate = false;
    this.root.add(this.placeholder, this.model);
  }

  setQuality(quality: RenderQuality) {
    this.quality = quality;
    this.anisotropy = TIERS[quality].anisotropy;
    tune(this.textures, this.anisotropy);
    if (this.opaque) this.opaque.bundle.needsUpdate = true;
    void this.detail?.update(quality, this.anisotropy);
  }

  setMap(id: string) {
    if (id === this.selected) return this.pending;
    this.clearMap();
    this.selected = id;
    this.mapTransform = previewTransform();
    this.placeholder.visible = true;
    this.request = new AbortController();
    this.pending = this.load(id, this.request.signal);
    return this.pending;
  }

  private async load(id: string, signal: AbortSignal) {
    const emit = (progress: MapLoadProgress | null) => {
      if (!signal.aborted) this.onProgress?.(progress);
    };
    emit({ mapId: id, mapName: id, phase: 'manifest', loadedBytes: 0, totalBytes: 0, percent: 0 });
    const entry = await lookupMap(id, signal).catch(() => undefined);
    if (signal.aborted || !entry) {
      emit(null);
      return;
    }
    const mapName = entry.name || id;
    const floors = entry.floors.toSorted((a, b) => a.minZ - b.minZ);
    this.floorGeometry = new FloorGeometry(floors.length === 2 ? floors[1].minZ : undefined);
    this.onFloors?.(floors);
    this.mapTransform = previewTransform(entry);
    const manager = new LoadingManager();
    const abort = () => manager.abort();
    signal.addEventListener('abort', abort);
    const textures: Texture[] = [];
    const slots: SurfaceSlots[] = [];
    const blobUrls: string[] = [];
    let gltf: GLTF | undefined;
    try {
      const navMaskPromise = entry.navMaskUrl ? loadNavMask(entry.navMaskUrl, signal) : Promise.resolve(undefined);
      const gltfUrl = new URL(entry.glbUrl, window.location.href).href;
      const lut = entry.lighting.colorLut;
      if (lut) {
        // Grade independently of geometry and detail downloads, including on Low.
        void fetch(new URL(lut.uri, gltfUrl), { signal }).then(async response => {
          if (!response.ok) throw new Error(`LUT HTTP ${response.status}`);
          const data = await response.arrayBuffer();
          signal.throwIfAborted();
          this.colorLut = createColorLut(lut.size, data);
        }).catch(error => {
          if (!signal.aborted) console.warn('Unable to load map color correction', error);
        });
      }
      emit({ mapId: id, mapName, phase: 'downloading', loadedBytes: 0, totalBytes: entry.fileSizeBytes || 0, percent: 1 });
      const bytes = await fetchCachedBuffer(gltfUrl, signal, undefined, 'model/gltf+json');
      signal.throwIfAborted();

      const baseDir = new URL('.', gltfUrl);
      let gltfJson: { buffers?: Array<{ uri?: string; byteLength?: number }> } | undefined;
      try {
        gltfJson = JSON.parse(new TextDecoder().decode(bytes));
      } catch {
        gltfJson = undefined;
      }
      const requiredBuffers = (gltfJson?.buffers ?? []).filter(
        (b): b is { uri: string; byteLength: number } =>
          typeof b.uri === 'string' && !b.uri.startsWith('data:') && !b.uri.startsWith('detail.'),
      );
      if (requiredBuffers.length > 0) {
        const totalBytes = requiredBuffers.reduce((sum, b) => sum + (b.byteLength || 0), 0);
        let loadedBytes = 0;
        let lastEmit = 0;
        emit({ mapId: id, mapName, phase: 'downloading', loadedBytes: 0, totalBytes, percent: 1 });
        const urlMap = new Map<string, string>();
        const group = new AbortController();
        const download = AbortSignal.any([signal, group.signal]);
        await Promise.all(requiredBuffers.map(async (b) => {
          const absUrl = new URL(b.uri, baseDir).href;
          const url = new URL(absUrl);
          url.search = new URL(gltfUrl).search;
          const buf = await fetchCachedBuffer(url.href, download, (delta) => {
            if (download.aborted) return;
            loadedBytes += delta;
            const now = performance.now();
            if (now - lastEmit >= 80 || loadedBytes >= totalBytes) {
              lastEmit = now;
              const percent = totalBytes > 0 ? Math.min(99, Math.round((loadedBytes / totalBytes) * 100)) : 0;
              emit({ mapId: id, mapName, phase: 'downloading', loadedBytes, totalBytes, percent });
            }
          });
          download.throwIfAborted();
          const blobUrl = URL.createObjectURL(new Blob([buf], { type: 'application/octet-stream' }));
          blobUrls.push(blobUrl);
          urlMap.set(absUrl, blobUrl);
          urlMap.set(b.uri, blobUrl);
        })).catch(error => {
          group.abort();
          throw error;
        });
        signal.throwIfAborted();
        manager.setURLModifier((url) => urlMap.get(url) ?? urlMap.get(new URL(url, baseDir).href) ?? url);
        emit({ mapId: id, mapName, phase: 'decoding', loadedBytes: totalBytes, totalBytes, percent: 100 });
      }

      const loader = new GLTFLoader(manager).setMeshoptDecoder(MeshoptDecoder);
      loader.register((parser) => ({
        name: 'Watch3DTextures',
        async beforeRoot() {
          const required = new Set<number>([parser.json.scenes[0].extras.lightMap]);
          for (const mat of parser.json.materials) {
            slots.push({
              material: slots.length, base: mat.pbrMetallicRoughness.baseColorTexture?.index,
              layer: mat.extras.layer, third: mat.extras.third,
              normalTexture: mat.normalTexture, occlusionTexture: mat.occlusionTexture,
            });
            delete mat.normalTexture;
            delete mat.occlusionTexture;
            for (const i of [mat.pbrMetallicRoughness.baseColorTexture?.index, mat.extras.layer, mat.extras.third]) {
              if (i != null) required.add(i);
            }
          }
          const results = await Promise.allSettled(Array.from(required, async i => {
            const texture = await parser.getDependency('texture', i);
            if (!texture) throw new Error(`Missing texture ${i}`);
            textures[i] = texture;
          }));
          signal.throwIfAborted();
          for (const result of results) if (result.status === 'rejected') throw result.reason;
        },
      }));
      gltf = await loader.parseAsync(bytes, baseDir.href);
      for (const url of blobUrls.splice(0)) URL.revokeObjectURL(url);
      signal.throwIfAborted();
      const { scene } = gltf;
      textures[scene.userData.lightMap].channel = 1;
      tune(textures, this.anisotropy);
      const transform = fitMap(gltf, entry);
      const detail = new MapDetail(gltf, slots, gltfUrl, this.effects);
      const converted = new Map<MeshStandardMaterial, MeshStandardNodeMaterial>();

      const revealQueue: Mesh[] = [];
      const exterior = exteriorPanels(id, textures, slots.length);
      if (exterior.length) scene.children[0].add(...exterior);
      scene.traverse((node) => {
        node.updateMatrix();
        node.matrixAutoUpdate = false;
        if (!(node instanceof Mesh)) return;
        if (!node.geometry.hasAttribute('normal')) node.geometry.computeVertexNormals();
        const sourceMat = node.material as MeshStandardMaterial;
        const surface = sourceMat.userData as Source2Surface;
        node.renderOrder = surface.order;
        node.receiveShadow = true;
        node.castShadow = !surface.noShadow;

        let nodeMat = converted.get(sourceMat);
        if (!nodeMat) {
          const assoc = gltf!.parser.associations.get(sourceMat);
          const detailSlot: SurfaceSlots | undefined = assoc?.materials != null
            ? slots[assoc.materials] : sourceMat.userData.panelSlots;
          nodeMat = createSource2MapMaterial(
            sourceMat,
            surface,
            textures,
            scene,
            entry.lighting,
            this.diorama,
            this.effects,
            detailSlot?.occlusionTexture?.texCoord ?? 0,
            detailSlot?.normalTexture?.texCoord ?? 0,
          );
          if (detailSlot) {
            detail.materials.set(nodeMat, detailSlot);
          }
          converted.set(sourceMat, nodeMat);
          sourceMat.dispose();
        }
        node.material = nodeMat;

        if (surface.water) {
          node.layers.set(TRANSLUCENT_LAYER);
          node.castShadow = false;
          this.effects.hasWater = true;
        }
        // Hide baked floating atmospheric mist sheets (e.g. de_ancient's 2917x2023 unlit Additive haze planes)
        const isMistSheet = surface.alpha === 'Additive' && surface.unlit && !surface.overlay && !surface.water && !surface.glass;
        node.visible = false;
        if (!isMistSheet) revealQueue.push(node);
      });

      this.lighting = entry?.lighting;
      this.baseSlab = buildDioramaBase(transform, entry);
      this.textures = textures;
      this.scenes = gltf.scenes;
      this.mapTransform = transform;
      this.model.visible = false;
      this.model.matrix.copy(transform.mapMatrix);
      this.model.matrixWorldNeedsUpdate = true;
      this.model.add(gltf.scene);
      this.root.add(this.baseSlab);

      const navMask = await navMaskPromise;
      signal.throwIfAborted();
      if (navMask && entry.navMaskBounds) {
        const [minX, minY, maxX, maxY, minZ, maxZ] = entry.navMaskBounds;
        this.navMaskTexture?.dispose();
        this.navMaskTexture = navMask;
        this.diorama.setNavMask(navMask);
        this.diorama.uNavBoundsXY.value.set(
          minX,
          minY,
          1 / Math.max(1, maxX - minX),
          1 / Math.max(1, maxY - minY),
        );
        this.diorama.uNavRangeZ.value.set(minZ, Math.max(1, maxZ - minZ));
        if (floors.length === 2) {
          // The same R/G/B height field drives the GPU cut and the framing.
          const image = navMask.image as HTMLImageElement;
          const canvas = document.createElement('canvas');
          canvas.width = image.width;
          canvas.height = image.height;
          const ctx = canvas.getContext('2d')!;
          ctx.drawImage(image, 0, 0);
          const pixels = ctx.getImageData(0, 0, image.width, image.height);
          const box = lowerFootprint(pixels, entry.navMaskBounds, floors[1].minZ);
          if (box) this.lowerClip = new Vector4(...box);
        }
      } else {
        this.diorama.setNavMask(FALLBACK_NAV_MASK);
      }

      const { min, max } = transform.bounds;
      this.fullClip.set(min.x, min.y, max.x, max.y);
      this.setFloor(this.floorRange);
      this.model.visible = true;
      this.placeholder.visible = false;

      // Amortize buffer uploads and pipeline creation across animation frames.
      // Build the static shadow once at the end, not for every partial map.
      const totalMeshes = revealQueue.length;
      const BATCH_SIZE = 12;
      for (let i = 0; i < totalMeshes; i += BATCH_SIZE) {
        signal.throwIfAborted();
        const end = Math.min(i + BATCH_SIZE, totalMeshes);
        for (let j = i; j < end; j++) this.floorGeometry.add(revealQueue[j]);
        emit({
          mapId: id,
          mapName,
          phase: 'decoding',
          loadedBytes: end,
          totalBytes: totalMeshes,
          percent: Math.min(99, Math.round((end / Math.max(1, totalMeshes)) * 100)),
        });
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      }
      signal.throwIfAborted();
      this.detail = detail;
      this.onMapReady?.();
      emit(null);
      await detail.update(this.quality, this.anisotropy);
      signal.throwIfAborted();
      // The exporter emits sibling primitives in a single local coordinate
      // system. Keep transparent, water and decal ordering in the scene list.
      const meshes = revealQueue.filter(m => !Array.isArray(m.material) &&
        !m.material.transparent && m.material.depthWrite && !m.layers.isEnabled(TRANSLUCENT_LAYER));
      const parent = meshes[0]?.parent;
      if (parent instanceof Group && meshes.every(m => m.parent === parent)) {
        const bundle = new BundleGroup();
        bundle.static = false; // Smoke, lights, camera and cut uniforms still change.
        this.opaque = { parent, meshes, bundle, lights: 0 };
      }
    } catch (error) {
      disposeMap(gltf?.scenes ?? [], textures);
      emit(null);
      if (!signal.aborted) console.error(`Unable to load map ${id}:`, error instanceof Error ? error.stack : error);
    } finally {
      signal.removeEventListener('abort', abort);
      for (const url of blobUrls) URL.revokeObjectURL(url);
    }
  }

  // A render bundle bypasses per-object frustum culling. Use it only in
  // wide shots. A new light layout, texture binding or draw range invalidates
  // recorded commands, while ordinary camera motion only updates uniforms.
  setWideView(wide: boolean, lights: number) {
    if (!this.opaque) return;
    const { parent, meshes, bundle } = this.opaque;
    if (wide !== !!bundle.parent) {
      if (wide) {
        parent.add(bundle);
        bundle.add(...meshes);
        bundle.needsUpdate = true;
      } else {
        parent.add(...meshes);
        bundle.removeFromParent();
      }
    }
    if (lights !== this.opaque.lights) {
      bundle.needsUpdate = true;
      this.opaque.lights = lights;
    }
  }

  invalidateBindings() {
    if (this.opaque) this.opaque.bundle.needsUpdate = true;
  }

  streamSurfaces(now: number, camera: PerspectiveCamera, height: number, focusDistance: number, mobile: boolean) {
    const near = focusDistance < MAP_WIDTH * 0.8;
    const mb = !near ? 0 : this.quality === 'ultra' ? 192 : this.quality === 'high' ? 96 : 0;
    if (this.detail?.streamSurfaces(now, camera, this.mapTransform, height, this.floorRange, this.diorama.uClipBoxXY.value,
      mb * 1024 * 1024 / (mobile ? 3 : 1))) this.invalidateBindings();
  }

  setCameraPosition(worldPos: Vector3, focus?: Vec3) {
    this.mapTransform.sandboxToSource2(worldPos, this.diorama.uCamSourcePos.value);
    const center = this.diorama.uFocus.value;
    if (focus) center.set(focus.x, focus.y, focus.z, 76 * 76);
    else center.w = 0;
  }

  get floorClip() {
    return this.floorRange.maxZ < Infinity ? this.lowerClip : undefined;
  }

  setFloor(range: FloorRange) {
    this.floorRange = range;
    const { minZ, maxZ } = range;
    this.diorama.uClipBoxXY.value.copy(this.floorClip ?? this.fullClip);
    this.diorama.uFloorRange.value.set(Math.max(-UNBOUNDED_Z, minZ), Math.min(UNBOUNDED_Z, maxZ));
    this.floorGeometry.setRange(minZ, maxZ);
    this.invalidateBindings();
  }

  setRoofCut(cut: boolean, underpass: boolean) {
    this.diorama.uRoofCut.value = Number(cut);
    this.diorama.uRevealLower.value = Number(underpass);
  }

  setBaseVisible(visible: boolean) {
    if (this.baseSlab) this.baseSlab.visible = visible;
  }

  private clearMap() {
    this.lighting = undefined;
    this.opaque = undefined;
    this.lowerClip = undefined;
    this.floorRange = ALL_HEIGHTS;
    this.floorGeometry = new FloorGeometry();
    this.diorama.uFloorRange.value.set(-UNBOUNDED_Z, UNBOUNDED_Z);
    this.request?.abort();
    this.colorLut?.dispose();
    this.colorLut = undefined;
    this.detail?.release();
    this.detail = undefined;
    this.effects.hasWater = false;
    this.navMaskTexture?.dispose();
    this.navMaskTexture = undefined;
    this.diorama.setNavMask(FALLBACK_NAV_MASK);
    disposeMap(this.scenes, this.textures);
    this.textures = [];
    this.scenes = [];
    if (this.baseSlab) {
      this.root.remove(this.baseSlab);
      disposeTree(this.baseSlab);
      this.baseSlab = undefined;
    }
  }

  dispose() {
    this.clearMap();
    disposeTree(this.root);
  }
}
