import { Box3, BufferGeometry, Vector3 } from 'three';

// The baked actor meshes have no bone weights. Rejoin the seams in the
// triangle graph and label each connected island by its first vertex. Use
// those labels as attachment points, keeping the UVs and hard normals intact.
function islands(geometry: BufferGeometry) {
  const p = geometry.getAttribute('position');
  const idx = geometry.index!;
  const parents = new Uint32Array(p.count);
  const seam = new Map<number, number>();
  function root(i: number) {
    while (parents[i] !== i) {
      parents[i] = parents[parents[i]];
      i = parents[i];
    }
    return i;
  }
  for (let i = 0; i < p.count; i++) {
    // 17 bits per axis at .001 units covers the full weapon export volume.
    const hash = (Math.round(p.getX(i) * 1000) * 131072 + Math.round(p.getY(i) * 1000)) * 131072
      + Math.round(p.getZ(i) * 1000);
    const other = seam.get(hash);
    parents[i] = other ?? i;
    if (other === undefined) seam.set(hash, i);
  }
  for (let i = 0; i < idx.count; i += 3) {
    const a = root(idx.getX(i)), b = root(idx.getX(i + 1)), c = root(idx.getX(i + 2));
    parents[a] = parents[b] = parents[c] = Math.min(a, b, c);
  }
  for (let i = 0; i < p.count; i++) parents[i] = root(i);
  return parents;
}

type Part = 'body' | 'magazine' | 'bolt' | 'suppressor' | 'blade' | 'handle';
type Joint = [island: number, ...attached: number[]];
type Joints = Partial<Record<Exclude<Part, 'body'>, Joint>>;

// First primitive in the corresponding public/actors/weapons mesh. Include
// cartridges, sights and fasteners with the assemblies they move with.
const joints: Record<string, Joints> = {
  ak47: { magazine: [1410], bolt: [3232] },
  aug: { magazine: [532] },
  awp: { magazine: [3787], bolt: [2465, 2250, 2652] },
  bizon: { magazine: [793] },
  cz75a: { magazine: [355] },
  deagle: { magazine: [344, 3671] },
  elite: { magazine: [5796], bolt: [324] },
  famas: { magazine: [1100] },
  fiveseven: { magazine: [539], bolt: [0, 1604] },
  g3sg1: { magazine: [2219] },
  galilar: { magazine: [1522] },
  glock: { magazine: [1019, 3386], bolt: [198] },
  hkp2000: { magazine: [464, 3827], bolt: [0] },
  m249: { magazine: [2914] },
  m4a1: { magazine: [1586], bolt: [7571] },
  m4a1_silencer: { magazine: [1856], bolt: [3794] },
  mac10: { magazine: [0] },
  mag7: { magazine: [829] },
  mp5sd: { magazine: [1047] },
  mp7: { magazine: [96] },
  mp9: { magazine: [545] },
  negev: { magazine: [2753] },
  nova: { bolt: [556] },
  p250: { magazine: [417, 3252], bolt: [0] },
  p90: { magazine: [642] },
  sawedoff: { bolt: [176] },
  scar20: { magazine: [2913] },
  sg556: { magazine: [2629] },
  ssg08: { magazine: [7809, 8582], bolt: [4372, 3047] },
  tec9: { magazine: [0] },
  ump45: { magazine: [254] },
  usp_silencer: { magazine: [838, 3481, 3084], bolt: [497, 1619], suppressor: [0] },
  knife_butterfly: {
    blade: [96, 5658, 6125],
    handle: [54, 66, 8, 2533, 1334, 1566, 6666, 7274, 530, 534, 579, 583, 587, 591,
      725, 729, 789, 793, 1107, 1111, 1318, 1322, 1326, 1330],
  },
};

// Dual weapons use the right weapon and a mirrored instance at the other
// wrist. Some exports also carry loose ammunition below the weapon.
export function partition(key: string, source: BufferGeometry) {
  const parts = new Map<Part, BufferGeometry>();
  if (!joints[key] && !['knife_push', 'revolver', 'xm1014'].includes(key)) {
    return parts.set('body', source);
  }
  const labels = islands(source);
  const groups = new Map<number, Part>();
  for (const [part, ids] of Object.entries(joints[key] ?? {})) {
    for (const id of ids) groups.set(id, part as Part);
  }
  const index = source.index!;
  const p = source.getAttribute('position');
  const magazine = joints[key]?.magazine;
  if (magazine) {
    // Cartridges, follower and spring can each be separate islands. Take
    // only whole islands inside the box, never a slice through the receiver.
    const point = new Vector3();
    const bounds = new Map<number, Box3>();
    for (let i = 0; i < p.count; i++) {
      const id = labels[i];
      let box = bounds.get(id);
      if (!box) bounds.set(id, box = new Box3());
      box.expandByPoint(point.fromBufferAttribute(p, i));
    }
    const inside = bounds.get(magazine[0])!.expandByScalar(.04);
    for (const [id, box] of bounds) {
      if (!groups.has(id) && inside.containsBox(box)) groups.set(id, 'magazine');
    }
  }
  const lists = new Map<Part, number[]>();
  for (let i = 0; i < index.count; i += 3) {
    const a = index.getX(i), b = index.getX(i + 1), c = index.getX(i + 2);
    const id = labels[a];
    if ((key === 'elite' && p.getZ(a) < 0) || (key === 'knife_push' && id === 0) ||
        (key === 'revolver' && p.getX(a) > 30) || (key === 'xm1014' && p.getY(a) < 52)) continue;
    let part = groups.get(id) ?? 'body';
    // The M4-S muzzle and can are welded to the barrel at the collar.
    if (key === 'm4a1_silencer' && Math.min(p.getX(a), p.getX(b), p.getX(c)) > 35.6) part = 'suppressor';
    let list = lists.get(part);
    if (!list) lists.set(part, list = []);
    list.push(a, b, c);
  }
  for (const [part, indices] of lists) {
    const geo = new BufferGeometry().setIndex(indices);
    for (const [name, attribute] of Object.entries(source.attributes)) geo.setAttribute(name, attribute);
    parts.set(part, geo);
  }
  return parts;
}
