import { Matrix4, Texture, TextureSource, type MeshStandardNodeMaterial, type PerspectiveCamera, type Vector4 } from 'three/webgpu';
import type { MapTransform } from './coords';
import type { DetailSlots } from './detailTextures';
import type { FloorRange } from './floors';
import { evictCachedPack } from './mapBuffers.ts';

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

interface Span { start: number; end: number }
type ReadPack = (url: string, signal: AbortSignal, options: { byteLength: number; range?: Span }) => Promise<ArrayBuffer>;

function covers({ start, end }: Span, { offset, length }: View) {
  return offset >= start && offset + length <= end;
}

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
  private readonly active = new Map<string, Span & { controller: AbortController }>();
  private readonly failed = new Map<string, number>();
  private readonly ready: { entry: Entry; image: ImageBitmap }[] = [];
  private index?: Index;
  private loading?: AbortController;
  private readonly wanted = new Set<Entry>();
  private bytes = 0;
  private budget = 0;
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
      const url = new URL('quality.glbuf', this.url);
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

  // Merge adjacent visible images to share an RTT. Don't put a large,
  // low-priority neighbor in front of the first small central texture.
  private span(first: Entry, byteLength: number): Span {
    const { uri, offset, length } = first.view;
    if (byteLength <= 32 * 1024) return { start: 0, end: byteLength };
    let start = offset, end = offset + length;
    const group = [...this.wanted].filter(e => e.view.uri === uri && this.needsImage(e))
      .sort((a, b) => a.view.offset - b.view.offset);
    const pivot = group.indexOf(first);
    // Split only the first wave. Once the center starts to resolve, the
    // cost of another round trip outweighs waiting for adjacent images.
    const join = (e: Entry) => this.resident.size > 0 || e.view.length <= 64 * 1024 || first.urgency - e.urgency <= 16;
    for (let i = pivot - 1; i >= 0; i--) {
      const { view } = group[i];
      if (view.offset + view.length !== start || !join(group[i])) break;
      start = view.offset;
    }
    for (let i = pivot + 1; i < group.length; i++) {
      const { view } = group[i];
      if (view.offset !== end || !join(group[i])) break;
      end += view.length;
    }
    return { start, end };
  }

  private async loadPack(first: Entry) {
    const { uri } = first.view;
    const byteLength = this.packSizes.get(uri)!;
    const span = this.span(first, byteLength);
    const request = { ...span, controller: new AbortController() };
    this.active.set(uri, request);
    const { signal } = request.controller;
    const url = new URL(uri, this.url).href;
    try {
      const buffer = await this.read(url, signal, { byteLength, range: span });
      // A floor change can select other views in this pack during either
      // await. The live Set iterator also sees entries added during decode.
      for (const entry of this.wanted) {
        if (signal.aborted) return;
        if (entry.view.uri !== uri || !covers(span, entry.view) || !this.needsImage(entry)) continue;
        // Keep a burst of cached ranges compressed until the GPU catches up.
        while (this.ready.length >= 3 && !signal.aborted) await new Promise(requestAnimationFrame);
        if (signal.aborted) return;
        if (!this.wanted.has(entry)) continue;
        const { offset, length, mimeType, width, height } = entry.view;
        const data = new Uint8Array(buffer, offset - span.start, length);
        let image;
        try {
          image = await createImageBitmap(new Blob([data], { type: mimeType }), {
            premultiplyAlpha: 'none', colorSpaceConversion: 'none',
          });
          if (image.width !== width || image.height !== height) {
            image.close();
            throw new Error('Incorrect HD mip dimensions');
          }
        } catch (error) {
          if (!signal.aborted) await evictCachedPack(url);
          throw error;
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
    if (now >= this.nextCheck || range !== this.range || budget !== this.budget) {
      this.range = range;
      this.budget = budget;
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
        if (!queue.some(e => e.view.uri === uri && covers(request, e.view))) request.controller.abort();
      }
      for (let i = this.ready.length - 1; i >= 0; i--) {
        if (!this.wanted.has(this.ready[i].entry)) this.ready.splice(i, 1)[0].image.close();
      }
      this.trim(budget);
    }

    if (this.settled) return false;
    const limit = this.resident.size ? 5 : 3;
    if (this.active.size < limit && this.ready.length < 2) {
      for (const entry of this.wanted) {
        const { uri } = entry.view;
        if (this.active.has(uri) || (this.failed.get(uri) ?? 0) > now || !this.needsImage(entry)) continue;
        void this.loadPack(entry);
        if (this.active.size === limit) break;
      }
    }
    // Leave room for presentation between uploads on an uncapped display.
    if (now < this.nextUpload) return false;
    const ready = this.ready.sort((a, b) => b.entry.urgency - a.entry.urgency).shift();
    if (!ready) {
      this.settled = this.active.size === 0;
      return false;
    }
    const { entry, image } = ready;
    this.trim(budget - entry.bytes);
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

  trim(budget: number) {
    for (const old of this.resident.keys()) {
      if (this.bytes <= budget) break;
      if (!this.wanted.has(old)) this.evict(old);
    }
  }

  pause() {
    this.loading?.abort();
    this.loading = undefined;
    for (const request of this.active.values()) request.controller.abort();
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
