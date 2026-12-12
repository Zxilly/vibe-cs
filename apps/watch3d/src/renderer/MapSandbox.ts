import { Box3, Group, Material, Mesh, Plane, Vector3 } from 'three';
import { GLTFLoader, type GLTF } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import type { MapManifest, MapManifestEntry, Vec3Tuple } from '../types/sandbox';
import { MapTransform } from './coords';
import { disposeTree, materialsOf } from './resources';
import { createPlaceholder, createPlinth } from './tabletop';

type MapEntry = MapManifestEntry & { coordSystem?: string };

async function lookupMap(id: string, signal: AbortSignal): Promise<MapEntry | undefined> {
  const response = await fetch('/maps/manifest.json', { signal });
  if (!response.ok) return;
  const manifest: Partial<MapManifest> = await response.json();
  const entry = manifest.maps?.find((map) => map.id === id);
  if (entry) return { ...entry, coordSystem: manifest.coordSystem };
}

function boxFromTuplePair(min?: Vec3Tuple, max?: Vec3Tuple): Box3 | undefined {
  if (!min || !max) return;
  if (
    max[0] > min[0]
    && max[1] > min[1]
    && Number.isFinite(min[2])
    && Number.isFinite(max[2])
  ) {
    return new Box3(new Vector3(min[0], min[1], min[2]), new Vector3(max[0], max[1], max[2]));
  }
}

function previewTransform(entry?: MapEntry) {
  const box = boxFromTuplePair(entry?.boundsMin, entry?.boundsMax)
    ?? boxFromTuplePair(entry?.playableBoundsMin, entry?.playableBoundsMax);
  if (box) {
    return new MapTransform(box, entry?.coordSystem !== 'three-yup');
  }
  return new MapTransform(new Box3(new Vector3(-3072, -3072, -128), new Vector3(3072, 3072, 640)), true);
}

function fitMap(gltf: GLTF, entry?: MapEntry) {
  const bounds = new Box3().setFromObject(gltf.scene);
  const size = bounds.getSize(new Vector3());
  const coords: unknown = entry?.coordSystem ?? gltf.scene.userData.coordSystem
    ?? gltf.userData.coordSystem ?? gltf.asset.extras?.coordSystem;
  // Untagged exports may already be Y-up. A level's thin axis distinguishes the two.
  const zUp = coords == null ? size.z < size.y : coords === 'source2-zup';
  // Raw source2-zup vertices already use the same units as a SandboxFrame.
  return new MapTransform(bounds, zUp, 1);
}

export class MapSandbox {
  readonly root = new Group();
  mapTransform = previewTransform();
  private readonly placeholder = createPlaceholder();
  private readonly model = new Group();
  private readonly loader = new GLTFLoader().setMeshoptDecoder(MeshoptDecoder);
  private readonly materials = new Set<Material>();
  private readonly cut = new Plane(new Vector3(0, -1, 0));
  private roofEnabled = false;
  private roofZ = 0;
  private scenes: Group[] = [];
  private request?: AbortController;
  private selected?: string;
  private pending?: Promise<void>;

  constructor() {
    this.model.matrixAutoUpdate = false;
    this.root.add(createPlinth(), this.placeholder, this.model);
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
    const entry = await lookupMap(id, signal).catch(() => undefined);
    if (signal.aborted) return;
    this.mapTransform = previewTransform(entry);
    let gltf: GLTF | undefined;
    try {
      const url = entry?.glbUrl || `/maps/${encodeURIComponent(id)}.glb`;
      const response = await fetch(url, { signal });
      if (!response.ok || response.headers.get('content-type')?.includes('text/html')) return;
      const bytes = await response.arrayBuffer();
      gltf = await this.loader.parseAsync(bytes, new URL('.', response.url).href);
      // Meshopt decoding can't be aborted once handed to GLTFLoader.
      if (signal.aborted) {
        disposeTree(...gltf.scenes);
        return;
      }
      const transform = fitMap(gltf, entry);
      gltf.scene.traverse((node) => {
        if (node instanceof Mesh) node.castShadow = node.receiveShadow = true;
        for (const material of materialsOf(node)) this.materials.add(material);
      });
      this.scenes = gltf.scenes;
      this.mapTransform = transform;
      this.model.matrix.copy(transform.mapMatrix);
      this.model.matrixWorldNeedsUpdate = true;
      this.model.add(gltf.scene);
      this.placeholder.visible = false;
      this.setRoofCut(this.roofEnabled, this.roofZ);
    } catch (error) {
      if (gltf) disposeTree(...gltf.scenes);
      if (!signal.aborted) console.warn(`Unable to load map ${id}`, error);
    }
  }

  setRoofCut(enabled: boolean, z: number) {
    this.roofEnabled = enabled;
    this.roofZ = z;
    this.cut.constant = this.mapTransform.source2ToSandbox({ x: 0, y: 0, z }).y;
    const planes = enabled ? [this.cut] : null;
    for (const material of this.materials) {
      if (material.clipShadows !== enabled) material.needsUpdate = true;
      material.clippingPlanes = planes;
      material.clipShadows = enabled;
    }
  }

  private clearMap() {
    this.request?.abort();
    disposeTree(...this.scenes);
    this.scenes = [];
    this.materials.clear();
  }

  dispose() {
    this.clearMap();
    disposeTree(this.root);
  }
}
