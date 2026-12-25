import { Matrix4, Texture, TextureSource, type MeshStandardNodeMaterial, type PerspectiveCamera, type Vector4 } from 'three/webgpu';
import type { MapTransform } from './coords';
import type { DetailSlots } from './detailTextures';
import type { FloorRange } from './floors';

export interface SurfaceSlots extends DetailSlots {
  material: number;
  cells?: Cell[];
  base?: number;
  layer?: number;
  third?: number;
}

type Cell = [x: number, y: number, z: number, radius: number, area: number, unitsPerUV: number,
  material: number, minZ: number, maxZ: number];
interface View {
  texture: number; width: number; height: number;
  uri: string; offset: number; length: number; mimeType: string;
}
interface Index { sceneRevision: string; cells: Cell[]; textures: View[] }
type Slot = 'map' | 'normalMap' | 'aoMap' | 's2BaseMap' | 's2LayerMap' | 's2ThirdMap';
type Surface = MeshStandardNodeMaterial & Partial<Record<Slot, Texture>>;
interface Binding { surface: Surface; slot: Slot; base: Texture }
interface Entry {
  view: View;
  bindings: Binding[];
  baseEdge: number;
  bytes: number;
  score: number;
  urgency: number;
}
interface Resident { image: ImageBitmap; textures: Texture[] }

// Score a surface by the pixels it covers and how far its projected UV tile
// exceeds the base mip. Work in Source coordinates, including Nuke's cut.
function rank(index: Index, materials: Entry[][], camera: PerspectiveCamera, transform: MapTransform,
  height: number, range: FloorRange, box: Vector4) {
  camera.updateMatrixWorld();
  const clip = new Matrix4().multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse)
    .multiply(transform.mapMatrix).elements;
  const focal = camera.projectionMatrix.elements[5] * transform.scale;
  const pixels = height * focal * 0.5;
  for (const [x, y, z, r, area, tile, material, minZ, maxZ] of index.cells) {
    const entries = materials[material];
    if (!entries || maxZ < range.minZ || minZ >= range.maxZ) continue;
    if (x + r < box.x || y + r < box.y || x - r > box.z || y - r > box.w) continue;
    const w = clip[3] * x + clip[7] * y + clip[11] * z + clip[15];
    if (w + r * transform.scale < camera.near) continue;
    const cx = Math.abs(clip[0] * x + clip[4] * y + clip[8] * z + clip[12]);
    const cy = Math.abs(clip[1] * x + clip[5] * y + clip[9] * z + clip[13]);
    if (cx > w + r * focal / camera.aspect || cy > w + r * focal) continue;
    const depth = Math.max(camera.near, w);
    const density = pixels / depth;
    const distanceSq = (cx * cx + cy * cy) / (depth * depth);
    const coverage = Math.min(area * density * density, height * height) / (1 + distanceSq);
    if (coverage < 256) continue;
    // Cells can overlap in projection. Use the strongest central patch for
    // delivery order, while all patches still count toward residency.
    const focus = coverage / (1 + 6 * distanceSq) ** 2;
    for (const entry of entries) {
      const ratio = tile * density / entry.baseEdge;
      if (ratio > 0.9) {
        const slot = entry.bindings[0].slot;
        const color = slot !== 'normalMap' && slot !== 'aoMap';
        entry.score += coverage * Math.min(3, ratio - 0.75) * (color ? 2 : 1);
        entry.urgency = Math.max(entry.urgency, focus * (color ? 8 : slot === 'normalMap' ? 1 : 0.5));
      }
    }
  }
}

type ReadPack = (url: string, signal: AbortSignal, options: { byteLength: number }) => Promise<ArrayBuffer>;

/** One stream per loaded map. Keep the base images intact for instant eviction. */
export class SurfaceStream {
  private readonly url: URL;
  private readonly revision: string;
  private readonly packSizes = new Map<string, number>();
  private readonly read: ReadPack;
  private readonly bindings: Map<MeshStandardNodeMaterial, SurfaceSlots>;
  private readonly entries = new Map<number, Entry>();
  private readonly materials: Entry[][] = [];
  private readonly resident = new Map<Entry, Resident>();
  private readonly active = new Map<string, AbortController>();
  private readonly failed = new Map<string, number>();
  private readonly ready: { entry: Entry; image: ImageBitmap }[] = [];
  private index?: Index;
  private loading?: AbortController;
  private readonly wanted = new Set<Entry>();
  private bytes = 0;
  private nextCheck = 0;
  private nextUpload = 0;
  private range?: FloorRange;
  private settled = false;

  constructor(url: URL, revision: string, bindings: Map<MeshStandardNodeMaterial, SurfaceSlots>, read: ReadPack) {
    this.url = url;
    this.revision = revision;
    this.bindings = bindings;
    this.read = read;
  }

  private async loadIndex() {
    const request = this.loading = new AbortController();
    try {
      const url = new URL('quality.json.gz', this.url);
      const response = await fetch(url, { signal: request.signal, cache: 'no-cache' });
      if (!response.ok || !response.body) throw new Error(`Texture index HTTP ${response.status}`);
      const json = response.body.pipeThrough(new DecompressionStream('gzip'));
      const index: Index = await new Response(json).json();
      request.signal.throwIfAborted();
      if (index.sceneRevision !== this.revision) throw new Error('Mismatched map texture index');
      const views = new Map(index.textures.map(view => [view.texture, view]));
      for (const { uri, offset, length } of index.textures) {
        this.packSizes.set(uri, Math.max(this.packSizes.get(uri) ?? 0, offset + length));
      }
      for (const [mat, slots] of this.bindings) {
        if (slots.cells) index.cells.push(...slots.cells);
        const surface = mat as Surface;
        const add = (slot: Slot, id?: number) => {
          const base = surface[slot];
          const view = id == null ? undefined : views.get(id);
          if (!view || !base || 'isDataTexture' in base) return;
          let entry = this.entries.get(view.texture);
          if (!entry) {
            const { width, height } = base.image as ImageBitmap;
            entry = { view, baseEdge: Math.max(width, height), bindings: [], bytes: 0, score: 0, urgency: 0 };
            this.entries.set(view.texture, entry);
          }
          // The same glTF image may require both sRGB and linear views.
          if (!entry.bindings.some(b => b.base === base)) entry.bytes += Math.ceil(view.width * view.height * 16 / 3);
          entry.bindings.push({ surface, slot, base });
          (this.materials[slots.material] ??= []).push(entry);
        };
        add(surface.map ? 'map' : 's2BaseMap', slots.base);
        add('s2LayerMap', slots.layer);
        add('s2ThirdMap', slots.third);
        add('normalMap', slots.normalTexture?.index);
        add('aoMap', slots.occlusionTexture?.index);
      }
      this.index = index;
      this.nextCheck = 0;
    } catch (error) {
      if (!request.signal.aborted) {
        console.warn('Unable to load surface index', error);
        this.nextCheck = performance.now() + 30000;
      }
    } finally {
      if (this.loading === request) this.loading = undefined;
    }
  }

  private needsImage(entry: Entry) {
    return !this.resident.has(entry) && !this.ready.some(r => r.entry === entry);
  }

  private async loadPack(uri: string) {
    const request = new AbortController();
    this.active.set(uri, request);
    const { signal } = request;
    try {
      const buffer = await this.read(new URL(uri, this.url).href, signal, { byteLength: this.packSizes.get(uri)! });
      // A floor change can select other views in this pack during either
      // await. The live Set iterator also sees entries added during decode.
      for (const entry of this.wanted) {
        if (signal.aborted) return;
        if (entry.view.uri !== uri || !this.needsImage(entry)) continue;
        const { offset, length, mimeType, width, height } = entry.view;
        const data = new Uint8Array(buffer, offset, length);
        const image = await createImageBitmap(new Blob([data], { type: mimeType }), {
          premultiplyAlpha: 'none', colorSpaceConversion: 'none',
        });
        if (image.width !== width || image.height !== height) {
          image.close();
          throw new Error('Incorrect HD mip dimensions');
        }
        if (signal.aborted || !this.wanted.has(entry)) image.close();
        else this.ready.push({ entry, image });
      }
    } catch (error) {
      if (!signal.aborted) {
        this.failed.set(uri, performance.now() + 30000);
        console.warn('Unable to stream map texture pack', uri, error);
      }
    } finally {
      if (this.active.get(uri) === request) this.active.delete(uri);
    }
  }

  private evict(entry: Entry) {
    const resident = this.resident.get(entry)!;
    for (const { surface, slot, base } of entry.bindings) surface[slot] = base;
    for (const texture of resident.textures) texture.dispose();
    resident.image.close();
    this.resident.delete(entry);
    this.bytes -= entry.bytes;
  }

  update(now: number, camera: PerspectiveCamera, transform: MapTransform, height: number,
    range: FloorRange, clip: Vector4, budget: number) {
    if (!this.index) {
      if (!this.loading && now >= this.nextCheck) void this.loadIndex();
      return false;
    }
    if (now >= this.nextCheck || range !== this.range) {
      this.range = range;
      this.settled = false;
      this.nextCheck = now + 180;
      for (const entry of this.entries.values()) entry.score = entry.urgency = 0;
      rank(this.index, this.materials, camera, transform, height, range, clip);
      const ranked = [...this.entries.values()].filter(entry => entry.score > 0);
      // Hysteresis keeps a moving director camera from thrashing at the cap.
      const priority = (entry: Entry) => entry.score * (this.resident.has(entry) ? 1.35 : 1);
      ranked.sort((a, b) => priority(b) - priority(a));
      let remaining = budget;
      const queue: Entry[] = [];
      for (const entry of ranked) {
        if (entry.bytes > remaining) continue;
        remaining -= entry.bytes;
        // Estimate time to the first image including one request round trip
        // (~48 KiB at 3 Mbps and 130 ms). Bucket near ties to absorb camera jitter.
        entry.urgency = Math.round(8 * Math.log2(entry.urgency / (entry.view.length + 48 * 1024)));
        queue.push(entry);
        const live = this.resident.get(entry);
        if (live) {
          this.resident.delete(entry);
          this.resident.set(entry, live);
        }
      }
      queue.sort((a, b) => b.urgency - a.urgency || a.view.texture - b.view.texture);
      this.wanted.clear();
      for (const entry of queue) this.wanted.add(entry);
      for (const [uri, request] of this.active) {
        if (![...this.wanted].some(entry => entry.view.uri === uri)) request.abort();
      }
    }

    if (this.settled) return false;
    if (this.active.size < 2 && this.ready.length < 2) {
      for (const entry of this.wanted) {
        const { uri } = entry.view;
        if (this.active.has(uri) || (this.failed.get(uri) ?? 0) > now || !this.needsImage(entry)) continue;
        void this.loadPack(uri);
        if (this.active.size === 2) break;
      }
    }
    // Leave room for presentation between uploads on an uncapped display.
    if (now < this.nextUpload) return false;
    const ready = this.ready.shift();
    if (!ready) {
      this.settled = this.active.size === 0;
      return false;
    }
    const { entry, image } = ready;
    if (!this.wanted.has(entry)) {
      image.close();
      return false;
    }
    for (const old of this.resident.keys()) {
      if (this.bytes + entry.bytes <= budget) break;
      if (!this.wanted.has(old)) this.evict(old);
    }
    const replacements = new Map<Texture, Texture>();
    const source = new TextureSource(image);
    for (const { surface, slot, base } of entry.bindings) {
      let texture = replacements.get(base);
      if (!texture) {
        texture = base.clone();
        texture.source = source;
        texture.needsUpdate = true;
        replacements.set(base, texture);
      }
      surface[slot] = texture;
    }
    this.resident.set(entry, { image, textures: [...replacements.values()] });
    this.bytes += entry.bytes;
    this.nextUpload = now + 10;
    return true;
  }

  pause() {
    this.loading?.abort();
    this.loading = undefined;
    for (const request of this.active.values()) request.abort();
    this.active.clear();
    for (const ready of this.ready) ready.image.close();
    this.ready.length = 0;
    this.wanted.clear();
    this.range = undefined;
  }

  clearTextures() {
    this.pause();
    for (const entry of this.resident.keys()) this.evict(entry);
  }
}
