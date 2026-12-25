import {
  BufferGeometry, Float32BufferAttribute, Mesh, MeshStandardMaterial, ShapeUtils,
  Uint8BufferAttribute, Vector2, type Texture,
} from 'three/webgpu';
import type { Source2Surface } from './shaders/source2Map';
import type { SurfaceSlots } from './surfaceStream';

type XY = [number, number];
type Finish = {
  texture: number;
  scale: number;
  tint: [number, number, number];
  light: [number, number, number, number];
};
type Panel = {
  name: string;
  finish: Finish;
  outline: XY[];
  top: number;
  // A wall follows an open polyline from left to right as seen from outside.
  bottom?: number | number[];
  startU?: number;
};

// Source coordinates measured at the wall crowns in the shipped glTFs.
// These shells lack exterior faces above first-person sightlines. Complete
// only the missing spans, using the UV scale, tint and vertex irradiance of
// adjacent roofs. Keep the factory skylight, alleys and courtyards open.
const plaster: Finish = { texture: 73, scale: 128, tint: [255, 255, 255], light: [28, 37, 47, 255] };
const stone: Finish = { texture: 32, scale: 179.2, tint: [255, 255, 255], light: [32, 34, 37, 254] };
const factory: Finish = { texture: 113, scale: 256, tint: [61, 61, 61], light: [35, 39, 44, 181] };
const spawnBrick: Finish = { texture: 47, scale: 256, tint: [255, 255, 255], light: [41, 40, 40, 254] };
// The arch is symmetric about Y = -1904. Follow its stone rim instead of
// extending a solid wall across the vehicle opening.
const halfArch = [[0, -125], [16.5, -129], [37, -133], [55, -138], [71, -145],
  [84, -153], [92, -162], [95, -171], [96, -180]];
const arch = [...halfArch.slice(1).reverse(), ...halfArch.map(([y, z]) => [-y, z])];

const panels: Record<string, Panel[]> = {
  de_nuke: [{
    name: 'West annex', top: 232,
    finish: { texture: 24, scale: 64, tint: [170, 171, 171], light: [22, 33, 44, 255] },
    outline: [[-3072, -2688], [-2292, -2688], [-2292, -1472], [-3016, -1472], [-3016, -2048], [-3072, -2048]],
  }],
  de_mirage: [
    { name: 'CT west wall', top: -32, bottom: -312, finish: spawnBrick, startU: -16,
      outline: [[-2112, -1696], [-2112, -1808]] },
    { name: 'CT arch', top: -32, bottom: arch.map(([, z]) => z), finish: spawnBrick, startU: 96,
      outline: arch.map(([y]) => [-2112, -1904 + y]) },
    { name: 'Palace tower', top: 556, finish: plaster,
      outline: [[852, -1696], [860, -1704], [1260, -1704], [1260, -1300],
        [1252, -1292], [860, -1292], [852, -1300]] },
    { name: 'Tower lintel', top: 540, bottom: 392, finish: stone,
      outline: [[860, -1704], [1260, -1704]] },
    { name: 'Tower base', top: 392, bottom: 240, finish: stone,
      outline: [[960, -1704], [1260, -1704]] },
    { name: 'Palace', top: 392, finish: plaster,
      outline: [[184, -2416], [200, -2428], [320, -2428], [800, -2460], [960, -2304], [960, -1704],
        [860, -1704], [852, -1696], [512, -1696], [224, -1752], [208, -1752], [208, -1884], [184, -1884]] },
    { name: 'Palace parapet', top: 392, bottom: 136, finish: stone,
      outline: [[320, -2428], [800, -2460]] },
    { name: 'Palace return', top: 392, bottom: 240, finish: stone,
      outline: [[800, -2460], [960, -2304], [960, -1704]] },
    { name: 'East wing', top: 240, finish: plaster,
      outline: [[960, -2376], [1088, -2376], [1088, -1896], [1216, -1896], [1216, -1984],
        [1312, -1984], [1312, -1768], [1260, -1768], [1260, -1704], [960, -1704]] },
    { name: 'East wing return', top: 240, bottom: 136, finish: stone,
      outline: [[960, -2376], [1088, -2376], [1088, -1896], [1216, -1896]] },
    { name: 'East alcove', top: 240, bottom: 208, finish: stone,
      outline: [[1216, -1896], [1216, -1984], [1312, -1984], [1312, -1768], [1260, -1768], [1260, -1704]] },
  ],
  de_cache: [
    { name: 'B hall south', top: 2390, finish: factory,
      outline: [[-446, -1810], [240, -1810], [240, -1233], [-446, -1233]] },
    { name: 'B hall north', top: 2390, finish: factory,
      outline: [[-446, -568], [240, -568], [240, -452], [-446, -452]] },
    { name: 'B hall end wall', top: 2390, bottom: 1612,
      finish: { texture: 50, scale: 256, tint: [255, 255, 255], light: [35, 39, 44, 255] },
      outline: [[-463, -1810], [257, -1810]] },
  ],
};

function panelGeometry({ top, bottom, outline, finish, startU = 0 }: Panel) {
  const geometry = new BufferGeometry();
  const xyz: number[] = [], uv: number[] = [], indices: number[] = [];
  const colors: number[] = [], lights: number[] = [];
  const vertex = ([x, y]: XY, z: number, u: number, v: number) => {
    xyz.push(x, y, z);
    uv.push(u / finish.scale, -v / finish.scale);
    colors.push(...finish.tint, 255);
    lights.push(...finish.light);
  };
  if (bottom === undefined) {
    for (const xy of outline) vertex(xy, top, ...xy);
    indices.push(...ShapeUtils.triangulateShape(outline.map(([x, y]) => new Vector2(x, y)), []).flat());
  } else {
    let u = startU;
    for (let i = 1; i < outline.length; i++) {
      const a = outline[i - 1], b = outline[i];
      const start = xyz.length / 3;
      const zA = typeof bottom === 'number' ? bottom : bottom[i - 1];
      const zB = typeof bottom === 'number' ? bottom : bottom[i];
      vertex(a, zA, u, zA);
      vertex(a, top, u, top);
      u += Math.hypot(b[0] - a[0], b[1] - a[1]);
      vertex(b, zB, u, zB);
      vertex(b, top, u, top);
      indices.push(start, start + 2, start + 1, start + 1, start + 2, start + 3);
    }
  }
  geometry.setAttribute('position', new Float32BufferAttribute(xyz, 3));
  geometry.setAttribute('uv', new Float32BufferAttribute(uv, 2));
  geometry.setAttribute('color', new Uint8BufferAttribute(colors, 4, true));
  geometry.setAttribute('_vlight', new Uint8BufferAttribute(lights, 4, true));
  geometry.setIndex(indices);
  geometry.computeVertexNormals();
  return geometry;
}

// Feed the same conversion, shadows, floor partitioning and bundle as the
// exported primitives. No overlapping copy of the original building is drawn.
export function exteriorPanels(mapId: string, textures: Texture[], firstMaterial = 0) {
  const materials = new Map<Finish, MeshStandardMaterial>();
  return (panels[mapId] ?? []).map(panel => {
    const { finish } = panel;
    let material = materials.get(finish);
    if (!material) {
      material = new MeshStandardMaterial({ map: textures[finish.texture], roughness: 1 });
      material.userData = {
        mode: 'base', alpha: 'Opaque', order: 0, overlay: false, noShadow: false, generic: true,
        lightmap: false, vertexLight: true, unlit: false, specular: [false, false], metalAlpha: false,
        glass: null, water: null, layer: null, third: null, tones: [],
      } satisfies Source2Surface;
      // The added roofs and walls share existing images but have no glTF
      // primitives. Give each finish its own set of spatial samples.
      const slots: SurfaceSlots = { material: firstMaterial + materials.size, base: finish.texture, cells: [] };
      material.userData.panelSlots = slots;
      materials.set(finish, material);
    }
    const mesh = new Mesh(panelGeometry(panel), material);
    const geometry = mesh.geometry;
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
    const { min, max } = geometry.boundingBox!;
    const { center, radius } = geometry.boundingSphere!;
    const dx = max.x - min.x, dy = max.y - min.y, dz = max.z - min.z;
    const slots: SurfaceSlots = material.userData.panelSlots;
    slots.cells!.push([center.x, center.y, center.z, radius, dx * dy + Math.hypot(dx, dy) * dz,
      finish.scale, slots.material, min.z, max.z]);
    mesh.name = panel.name;
    return mesh;
  });
}
