import {
  Box3, Color, DoubleSide, Group, Material, Mesh, MeshStandardMaterial, ShaderChunk, Vector3,
} from 'three';
import { RoundedBoxGeometry } from 'three/addons/geometries/RoundedBoxGeometry.js';
import { GLTFLoader, type GLTF } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import type { MapLighting, MapManifest, MapManifestEntry, Vec3Tuple } from '../types/sandbox';
import { MapTransform } from './coords';
import { disposeTree, materialsOf } from './resources';
import { createPlaceholder } from './tabletop';

type MapEntry = MapManifestEntry & { coordSystem?: string };

interface DioramaUniforms {
  uRoofCut: { value: number };
  uRoofZ: { value: number };
  uWallCapZ: { value: number };
  uFloorMinZ: { value: number };
  uBackfaceBase: { value: Color };
}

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

function backfaceColor(light?: MapLighting): Color {
  const [r, g, b] = light?.groundColor ?? [0.22, 0.21, 0.2];
  return new Color(
    0.045 + Math.min(r, 0.6) * 0.09,
    0.046 + Math.min(g, 0.6) * 0.085,
    0.05 + Math.min(b, 0.6) * 0.08,
  );
}

/**
 * CS2 map surface shading + architectural diorama presentation:
 * 1. Unpacks baked CS2 irradiance (`_vlight`) and surface PBR (`_surface`) matching `map_full.wgsl`.
 * 2. Smart ceiling-only cutout: discards downward-facing interior ceilings and non-playable rooftops
 *    without slicing playable walls/floors at waist height.
 * 3. DoubleSide with solid matte architectural backface coloring so single-sided Source 2 shells
 *    never look see-through or fragmented from outside.
 */
function shadeMap(
  material: MeshStandardMaterial,
  light: MapLighting | undefined,
  diorama: DioramaUniforms,
) {
  material.flatShading = true;
  material.side = DoubleSide;
  material.onBeforeCompile = (shader) => {
    shader.uniforms.sunRoughness = { value: light?.sunShadow.min_roughness ?? 0.25 };
    shader.uniforms.uHasLight = { value: light ? 1 : 0 };
    shader.uniforms.uRoofCut = diorama.uRoofCut;
    shader.uniforms.uRoofZ = diorama.uRoofZ;
    shader.uniforms.uWallCapZ = diorama.uWallCapZ;
    shader.uniforms.uFloorMinZ = diorama.uFloorMinZ;
    shader.uniforms.uBackfaceBase = diorama.uBackfaceBase;

    const varyings = 'varying vec4 vLight, vSurface;\nvarying vec3 vSourcePos;\n';
    shader.vertexShader = varyings + 'attribute vec4 _vlight, _surface;\n' + shader.vertexShader
      .replace('#include <color_vertex>', `#include <color_vertex>
        vLight = vec4(_vlight.rgb * _vlight.rgb * 25., _vlight.a);
        vSurface = _surface;
        vSourcePos = position;`);

    const lights = ShaderChunk.lights_fragment_begin.replace(
      'getDirectionalLightInfo( directionalLight, directLight );',
      '$& directLight.color *= mix(1.0, vLight.a, uHasLight);',
    );

    const header = varyings
      + 'uniform float sunRoughness, uHasLight, uRoofCut, uRoofZ, uWallCapZ, uFloorMinZ;\n'
      + 'uniform vec3 uBackfaceBase;\n';

    shader.fragmentShader = header + shader.fragmentShader
      .replace('#include <clipping_planes_fragment>', `#include <clipping_planes_fragment>
        vec3 s2FaceN = normalize(cross(dFdx(vSourcePos), dFdy(vSourcePos)));
        if (uRoofCut > 0.5) {
          // Discard interior ceilings (facing downward) and high non-playable rooftops,
          // while preserving full architectural walls and elevated playable floors.
          if (s2FaceN.z < -0.55) discard;
          if (s2FaceN.z > 0.55 && vSourcePos.z > uRoofZ + 76.0) discard;
          if (vSourcePos.z > uWallCapZ) discard;
        }`)
      .replace('#include <roughnessmap_fragment>', 'float roughnessFactor = mix(roughness, max(vSurface.r, sunRoughness), uHasLight);')
      .replace('#include <metalnessmap_fragment>', 'float metalnessFactor = mix(metalness, vSurface.b, uHasLight);')
      .replace('#include <lights_fragment_begin>', lights)
      .replace('#include <lights_fragment_end>', `
        if (uHasLight > 0.5) {
          irradiance = mix(irradiance, PI * vLight.rgb, vSurface.a) * vSurface.g;
        }
        #include <lights_fragment_end>`)
      .replace('#include <opaque_fragment>', `
        if (!gl_FrontFacing) {
          float h = clamp((vSourcePos.z - uFloorMinZ) / 420.0, 0.0, 1.0);
          float rim = mix(0.72, 1.22, h);
          outgoingLight = uBackfaceBase * rim;
        }
        #include <opaque_fragment>`);
  };
  material.needsUpdate = true;
}

function buildDioramaBase(transform: MapTransform, entry?: MapEntry): Mesh {
  const pMin = entry?.playableBoundsMin ?? entry?.boundsMin;
  const pMax = entry?.playableBoundsMax ?? entry?.boundsMax;
  const minPt = pMin
    ? transform.source2ToSandbox({ x: pMin[0], y: pMin[1], z: pMin[2] })
    : new Vector3(-5.1, 0.02, -5.1);
  const maxPt = pMax
    ? transform.source2ToSandbox({ x: pMax[0], y: pMax[1], z: pMax[2] })
    : new Vector3(5.1, 0.02, 5.1);

  const width = Math.min(11.3, Math.max(4.5, Math.abs(maxPt.x - minPt.x) + 0.9));
  const depth = Math.min(11.3, Math.max(4.5, Math.abs(maxPt.z - minPt.z) + 0.9));
  const cx = (minPt.x + maxPt.x) * 0.5;
  const cz = (minPt.z + maxPt.z) * 0.5;
  const topY = Math.max(0.02, Math.min(minPt.y, maxPt.y) + 0.03);
  const height = Math.max(0.14, topY + 0.08);

  const [gr, gg, gb] = entry?.lighting?.groundColor ?? [0.22, 0.21, 0.2];
  const color = new Color(
    0.075 + Math.min(gr, 0.6) * 0.14,
    0.076 + Math.min(gg, 0.6) * 0.13,
    0.08 + Math.min(gb, 0.6) * 0.12,
  );

  const slab = new Mesh(
    new RoundedBoxGeometry(width, height, depth, 2, 0.045),
    new MeshStandardMaterial({ color, roughness: 0.92, metalness: 0.04 }),
  );
  slab.position.set(cx, topY - height * 0.5, cz);
  slab.receiveShadow = true;
  slab.castShadow = false;
  return slab;
}

export class MapSandbox {
  lighting?: MapLighting;
  readonly root = new Group();
  mapTransform = previewTransform();
  private readonly placeholder = createPlaceholder();
  private readonly model = new Group();
  private readonly loader = new GLTFLoader().setMeshoptDecoder(MeshoptDecoder);
  private readonly materials = new Set<Material>();
  private readonly diorama: DioramaUniforms = {
    uRoofCut: { value: 1 },
    uRoofZ: { value: 260 },
    uWallCapZ: { value: 480 },
    uFloorMinZ: { value: -200 },
    uBackfaceBase: { value: new Color(0x16171a) },
  };
  private roofEnabled = true;
  private roofZ = 260;
  private scenes: Group[] = [];
  private baseSlab?: Mesh;
  private request?: AbortController;
  private selected?: string;
  private pending?: Promise<void>;

  constructor() {
    this.model.matrixAutoUpdate = false;
    this.root.add(this.placeholder, this.model);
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
        if (node instanceof Mesh) {
          node.castShadow = node.receiveShadow = true;
          if (!node.geometry.hasAttribute('normal')) node.geometry.computeVertexNormals();
        }
        for (const material of materialsOf(node)) this.materials.add(material);
      });
      this.lighting = entry?.lighting;
      const floorMinZ = entry?.playableBoundsMin?.[2] ?? entry?.boundsMin?.[2] ?? -200;
      const playableMaxZ = entry?.playableBoundsMax?.[2] ?? this.roofZ;
      this.diorama.uFloorMinZ.value = floorMinZ;
      this.diorama.uBackfaceBase.value.copy(backfaceColor(this.lighting));
      this.diorama.uWallCapZ.value = Math.max(this.roofZ, playableMaxZ) + 230;
      for (const material of this.materials) {
        if (material instanceof MeshStandardMaterial) {
          shadeMap(material, this.lighting, this.diorama);
        }
      }
      this.scenes = gltf.scenes;
      this.mapTransform = transform;
      this.model.matrix.copy(transform.mapMatrix);
      this.model.matrixWorldNeedsUpdate = true;
      this.model.add(gltf.scene);

      this.baseSlab = buildDioramaBase(transform, entry);
      this.root.add(this.baseSlab);

      this.placeholder.visible = false;
      this.setRoofCut(this.roofEnabled, entry?.defaultRoofCutZ ?? this.roofZ);
    } catch (error) {
      if (gltf) disposeTree(...gltf.scenes);
      if (!signal.aborted) console.warn(`Unable to load map ${id}`, error);
    }
  }

  setRoofCut(enabled: boolean, z: number) {
    this.roofEnabled = enabled;
    this.roofZ = z;
    this.diorama.uRoofCut.value = enabled ? 1 : 0;
    this.diorama.uRoofZ.value = z;
    this.diorama.uWallCapZ.value = z + 230;
  }

  private clearMap() {
    this.lighting = undefined;
    this.request?.abort();
    disposeTree(...this.scenes);
    this.scenes = [];
    if (this.baseSlab) {
      this.root.remove(this.baseSlab);
      disposeTree(this.baseSlab);
      this.baseSlab = undefined;
    }
    this.materials.clear();
  }

  dispose() {
    this.clearMap();
    disposeTree(this.root);
  }
}
