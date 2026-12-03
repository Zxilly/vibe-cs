/**
 * Synthetic player assets for browser development. Box figures use a world rig with directional gaits
 * and a separate in-eye arm rig. The weapon models share simple geometry and have posed attachment points.
 */
import { crc32 } from '../data/compressedBinary';
import type { PlayerDirection, PlayerModelRole, PlayerMotion, PoseClass } from '../data/playerAssetBinary';

type Point = readonly [number, number, number];
type Quaternion = readonly [number, number, number, number];
interface Transform { readonly t: Point; readonly q: Quaternion; readonly s: number }

/** Name, parent and bind translation; every bind rotation is the identity. Feet at the origin, facing +X. */
const BONES: readonly (readonly [string, number, Point])[] = [
  ['root_motion', -1, [0, 0, 0]],
  ['pelvis', 0, [0, 0, 38]],
  ['spine_0', 1, [0, 0, 8]],
  ['head', 2, [0, 0, 24]],
  ['arm_upper_L', 2, [0, 9, 18]],
  ['arm_upper_R', 2, [0, -9, 18]],
  ['leg_upper_L', 1, [0, 5, -2]],
  ['leg_upper_R', 1, [0, -5, -2]],
  ['ball_L', 6, [3, 0, -36]],
  ['ball_R', 7, [3, 0, -36]],
  ['wpn', 5, [2, 3, -18]],
  ['wpnHand_L', 10, [5, 13, 1]],
  ['wpnHand_R', 10, [0, -5, 0]],
];
const BONE = Object.fromEntries(BONES.map(([name], index) => [name, index])) as Record<string, number>;
const IDENTITY: Quaternion = [0, 0, 0, 1];
const WORLD_RIG = 'animation/skeletons/characters/worldmodel.vnmskel';
const VIEWMODEL_RIG = 'animation/skeletons/characters/viewmodel.vnmskel';
const WEAPON_RIG = 'mock/weapon.vnmskel';
const VIEW_BONES = [
  ['root_motion', -1, [0, 0, 0]],
  ['wpn', 0, [13, -4, -3]],
  ['hand_R', 1, [0, 0, -2]],
  ['hand_L', 1, [10, 0, -2]],
] as const;
const GUN_BONES = [['weapon', -1, [0, 0, 0]], ['clip', 0, [2, 0, -3]]] as const;

/** A rotation of `angle` radians about the lateral axis (Y): positive swings a leg backward. */
const pitch = (angle: number): Quaternion => [0, Math.sin(angle / 2), 0, Math.cos(angle / 2)];

/** The bind pose with some bones changed. */
function posed(changes: Readonly<Record<string, Partial<Transform>>> = {}): Transform[] {
  return BONES.map(([name, , t]) => ({ t, q: IDENTITY, s: 1, ...changes[name] }));
}

function crouched(changes: Readonly<Record<string, Partial<Transform>>> = {}): Transform[] {
  return posed({
    pelvis: { t: [0, 0, 24] },
    leg_upper_L: { q: pitch(-1.1) },
    leg_upper_R: { q: pitch(-1.1) },
    spine_0: { q: pitch(0.3) },
    ...changes,
  });
}

/** Holding something forward: the right hand's gun turned back to level. */
const ARMS = { arm_upper_L: { q: pitch(-1.2) }, arm_upper_R: { q: pitch(-1.3) }, wpn: { q: pitch(1.3) } } as const;

const GAITS: readonly { readonly motion: PlayerMotion; readonly duration: number; readonly speed: number; readonly swing: number }[] = [
  { motion: 'run', duration: 0.7, speed: 220, swing: 0.7 },
  { motion: 'walk', duration: 1, speed: 120, swing: 0.4 },
  { motion: 'crouch', duration: 1.2, speed: 75, swing: 0.3 },
];
const DIRECTIONS: readonly PlayerDirection[] = ['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw'];
const CLASSES: readonly PoseClass[] = ['rifle', 'pistol', 'knife'];
/** Frames of a gait, the last repeating the first. */
const GAIT_FRAMES = 9;

interface ClipSource {
  readonly name: string;
  readonly class: PoseClass;
  readonly motion: PlayerMotion;
  readonly direction: PlayerDirection | null;
  readonly duration: number;
  readonly speed: number | null;
  readonly frames: readonly (readonly Transform[])[];
}

function clips(): ClipSource[] {
  const result: ClipSource[] = [];
  for (const poseClass of CLASSES) {
    const arms = poseClass === 'knife' ? {} : ARMS;
    result.push({ name: `idle_${poseClass}`, class: poseClass, motion: 'idle', direction: null, duration: 0, speed: null, frames: [posed(arms)] });
    result.push({ name: `idle_crouch_${poseClass}`, class: poseClass, motion: 'idleCrouch', direction: null, duration: 0, speed: null,
      frames: [crouched(arms)] });
    const actions: [PlayerMotion, number, Transform[]][] = [
      ['jump', 0.65, posed({ ...arms, leg_upper_L: { q: pitch(-0.9) }, leg_upper_R: { q: pitch(-0.65) } })],
      ['jumpCrouch', 0.65, crouched(arms)],
      ['turnLeft', 0.4, posed({ ...arms, leg_upper_L: { q: pitch(0.48) } })],
      ['turnRight', 0.4, posed({ ...arms, leg_upper_R: { q: pitch(0.48) } })],
      ['plant', 1, crouched(arms)],
      ['defuse', 1, crouched(arms)],
      ['flashed', 0.25, posed({ ...arms, arm_upper_L: { q: pitch(-2.35) } })],
      ['death', 0.75, posed({ pelvis: { t: [0, 0, 5], q: pitch(Math.PI / 2) } })],
    ];
    for (const [motion, duration, to] of actions) {
      result.push({ name: `${motion}_${poseClass}`, class: poseClass, motion, direction: null, duration, speed: null,
        frames: [posed(arms), to] });
    }
    for (const { motion, duration, speed, swing } of GAITS) {
      for (const direction of DIRECTIONS) {
        const frames = Array.from({ length: GAIT_FRAMES }, (_, frame) => {
          // The last frame is the first again.
          const angle = swing * Math.sin((2 * Math.PI * (frame % (GAIT_FRAMES - 1))) / (GAIT_FRAMES - 1));
          const legs = { leg_upper_L: { q: pitch(angle) }, leg_upper_R: { q: pitch(-angle) } };
          return motion === 'crouch'
            ? crouched({ ...arms, leg_upper_L: { q: pitch(-1.1 + angle) }, leg_upper_R: { q: pitch(-1.1 - angle) } })
            : posed({ ...arms, ...legs });
        });
        result.push({ name: `${motion}_${direction}_${poseClass}`, class: poseClass, motion, direction, duration, speed, frames });
      }
    }
  }
  return result;
}

/** Item definition, name, class and delta of the weapons the mock replays carry. */
const WEAPONS: readonly (readonly [number, string, PoseClass, string | null])[] = [
  [1, 'weapon_deagle', 'pistol', null],
  [2, 'weapon_elite', 'pistol', null],
  [4, 'weapon_glock', 'pistol', null],
  [7, 'weapon_ak47', 'rifle', 'ak'],
  [9, 'weapon_awp', 'rifle', null],
  [16, 'weapon_m4a1', 'rifle', null],
  [32, 'weapon_hkp2000', 'pistol', null],
  [42, 'weapon_knife', 'knife', null],
  [43, 'weapon_flashbang', 'knife', 'grenade'],
  [44, 'weapon_hegrenade', 'knife', 'grenade'],
  [45, 'weapon_smokegrenade', 'knife', 'grenade'],
  [46, 'weapon_molotov', 'knife', 'grenade'],
  [47, 'weapon_decoy', 'knife', 'grenade'],
  [48, 'weapon_incgrenade', 'knife', 'grenade'],
  [49, 'weapon_c4', 'pistol', null],
  [59, 'weapon_knife_t', 'knife', null],
  [60, 'weapon_m4a1_silencer', 'rifle', null],
  [61, 'weapon_usp_silencer', 'pistol', null],
];

/** The binary section of a container: every member on a four-byte boundary. */
class Section {
  private readonly parts: Uint8Array[] = [];
  private length = 0;

  append(data: Float32Array | Uint16Array | Uint8Array): number {
    const offset = this.length;
    const bytes = new Uint8Array((data.byteLength + 3) & ~3);
    bytes.set(new Uint8Array(data.buffer, data.byteOffset, data.byteLength));
    this.parts.push(bytes);
    this.length += bytes.length;
    return offset;
  }

  pose(frames: readonly (readonly Transform[])[]): { translations: number; rotations: number; scales: number } {
    const all = frames.flat();
    return {
      translations: this.append(Float32Array.from(all.flatMap(({ t }) => t))),
      rotations: this.append(Float32Array.from(all.flatMap(({ q }) => q))),
      scales: this.append(Float32Array.from(all.map(({ s }) => s))),
    };
  }

  /** Constant channels in the kit's packed track representation. */
  constantTrack(bones: readonly (readonly [string, number, Point])[]) {
    const bytes = new Uint8Array(bones.length * 33);
    const data = new DataView(bytes.buffer);
    for (const [bone, [, , translation]] of bones.entries()) {
      [...translation, ...IDENTITY, 1].forEach((value, channel) => data.setFloat32(bone * 33 + 1 + channel * 4, value, true));
    }
    return { offset: this.append(bytes), length: bytes.length };
  }

  /** The header, the manifest padded to four bytes and this section, checksummed as the Rust writer does. */
  container(magic: string, version: number, manifest: unknown): ArrayBuffer {
    const encoder = new TextEncoder();
    let json = JSON.stringify(manifest);
    json += ' '.repeat((4 - (encoder.encode(json).length % 4)) % 4);
    const text = encoder.encode(json);
    const output = new Uint8Array(16 + text.length + this.length);
    output.set(encoder.encode(magic));
    output.set(text, 16);
    let offset = 16 + text.length;
    for (const part of this.parts) { output.set(part, offset); offset += part.length; }
    const header = new DataView(output.buffer);
    header.setUint32(4, version, true);
    header.setUint32(8, text.length, true);
    header.setUint32(12, crc32(output.subarray(16)), true);
    return output.buffer;
  }
}

function skeletonMember(section: Section, bones: readonly (readonly [string, number, Point])[]) {
  return {
    bones: bones.map(([name]) => name),
    parents: bones.map(([, parent]) => parent),
    bind: section.pose([bones.map(([, , t]) => ({ t, q: IDENTITY, s: 1 }))]),
  };
}

/** Synthetic sprites for the development bridge. The alpha selectors shape the flame and flare. */
export function mockUtilitySprites(): ArrayBuffer {
  const section = new Section();
  const sprite = (alpha: readonly number[], color: number) => {
    const bytes = new Uint8Array(16);
    bytes.set([255, 0]);
    let selectors = 0n;
    for (const [pixel, selector] of alpha.entries()) selectors |= BigInt(selector) << BigInt(pixel * 3);
    for (let i = 0; i < 6; i++) bytes[i + 2] = Number((selectors >> BigInt(i * 8)) & 255n);
    bytes[8] = color & 255;
    bytes[9] = color >> 8;
    return { encoding: 'bc3', mips: [{ width: 4, height: 4, offset: section.append(bytes), length: bytes.length }] };
  };
  const texture = sprite([1, 7, 1, 1, 1, 4, 6, 1, 7, 2, 3, 7, 7, 0, 0, 7], 0xff96);
  const heFlare = sprite([1, 7, 7, 1, 7, 0, 0, 7, 7, 0, 0, 7, 1, 7, 7, 1], 0xffff);
  const bounds = [0, 0, 1, 1];
  const sequences = [{ id: 0, clamp: false, totalTime: 1, frames: [{ duration: 1, cropped: bounds, uncropped: bounds }] }];
  const molotovOutline = { texture: sprite([1, 7, 1, 1, 7, 7, 7, 1, 7, 7, 3, 7, 7, 0, 0, 7], 0x8410), sequences };
  // One mode-3 BC6H block with grayscale endpoints and a flame-shaped index mask.
  const hdr = new Uint8Array([3, 0, 0, 0, 0x50, 0x4f, 0x3d, 0xf5, 0x30, 0, 0x60, 4, 0xc1, 7, 0xf0, 0x1c]);
  const incendiaryOutline = { texture: { encoding: 'bc6h',
    mips: [{ width: 4, height: 4, offset: section.append(hdr), length: hdr.length }] }, sequences };
  const molotovCenter = { texture: sprite([1, 7, 1, 1, 1, 5, 7, 1, 7, 2, 3, 1, 7, 0, 0, 7], 0xff96), sequences };
  const floats = (values: number[]) => section.append(Float32Array.from(values));
  const snapshot = (radius: number) => {
    const ring = Array.from({ length: 8 }, (_, i) => [Math.cos(i * Math.PI / 4), Math.sin(i * Math.PI / 4), 0]);
    return { count: ring.length, positions: floats(ring.flat().map((v) => v * radius)), normals: floats(ring.flat()),
      radii: floats(ring.map(() => 1)) };
  };
  const fireEdge = { ...snapshot(30), opacity: null, scratch: null };
  const fireFiller = { ...snapshot(12), opacity: floats(Array(8).fill(0.75)), scratch: floats(Array(8).fill(15)) };
  const smokeNoise = { edge: 2, offset: section.append(Uint8Array.from({ length: 16 }, (_, i) => i)) };
  const incendiaryGas = { texture: sprite([1, 7, 1, 1, 6, 0, 0, 7, 1, 7, 6, 7, 1, 1, 1, 1], 0xff80), sequences };
  const soft = [1, 7, 7, 1, 7, 0, 0, 7, 7, 0, 0, 7, 1, 7, 7, 1];
  const ctIgnitionBurst = { texture: sprite(soft, 0xff96), sequences };
  const heLens = sprite(soft, 0xffff);
  const heFireballSmoke = { texture: sprite(soft, 0x8410), sequences };
  const heFireballHeat = { texture: sprite(soft, 0xff96), sequences };
  const heFireballFlame = { texture: sprite(soft, 0xff80), sequences };
  const smokeDither = { edge: 2, offset: section.append(Uint8Array.of(0, 85, 170, 255)) };
  const rgba = (alpha: (x: number, y: number) => number) => {
    const edge = 16;
    const bytes = new Uint8Array(edge * edge * 4).fill(255);
    for (let y = 0; y < edge; y++) for (let x = 0; x < edge; x++) {
      bytes[(x + y * edge) * 4 + 3] = alpha((x + 0.5) / edge - 0.5, (y + 0.5) / edge - 0.5);
    }
    return { encoding: 'rgba8', mips: [{ width: edge, height: edge, offset: section.append(bytes), length: bytes.length }] };
  };
  const decal = () => {
    // A transparent BC7 mode-6 block. Development assets have no authored decals.
    const bytes = new Uint8Array(16);
    bytes[0] = 0x40;
    return { encoding: 'bc7', mips: [{ width: 4, height: 4, offset: section.append(bytes), length: bytes.length }] };
  };
  const sheet = (color: number) => ({ texture: sprite(soft, color), sequences });
  const native = {
    textures: {
      scopeCircle: rgba((x, y) => Math.hypot(x, y) > 0.47 ? 255 : 0),
      scopeLens: rgba(() => 0),
      scopeLineBlur: rgba((x) => 220 * Math.exp(-80 * x * x)),
      tracer: rgba((x, y) => 255 * Math.exp(-16 * (x * x + y * y))),
      molotovScorch: decal(), heScorch: decal(), bloodDecal: decal(), concreteDecal: decal(),
      woodDecal: decal(), metalDecal: decal(),
      c4Led: rgba((x, y) => 255 * Math.exp(-16 * (x * x + y * y))),
      c4Cookie: rgba((x, y) => 255 * Math.exp(-16 * (x * x + y * y))),
    },
    sheets: {
      muzzleFire: sheet(0xff96), muzzleFlame: sheet(0xff80), muzzleAlternate: sheet(0xff96), muzzleSmoke: sheet(0x8410),
      impactSpark: sheet(0xffff), impactDust: sheet(0xc630), bloodSpray: sheet(0xa800), headshot: sheet(0xffff),
    },
  };
  return section.container('VSPR', 7, {
    incendiaryGas, ctIgnitionBurst, smokeDither, flashSprite: null, smokeNoise, texture, heFlare, heLens, heFireballSmoke, heFireballHeat,
    heFireballFlame, sequences, molotovOutline, incendiaryOutline, molotovCenter, fireEdge, fireFiller, native,
  });
}

export function mockPlayerKit(): ArrayBuffer {
  const section = new Section();
  const skeletons = [
    { ...skeletonMember(section, BONES), path: WORLD_RIG, secondaryMounts: { 2: BONE['wpn'] } },
    { ...skeletonMember(section, VIEW_BONES), path: VIEWMODEL_RIG, secondaryMounts: { 2: 1 } },
    { ...skeletonMember(section, GUN_BONES), path: WEAPON_RIG, secondaryMounts: {} },
  ];
  const clipMembers = clips().map(({ frames, duration, ...clip }) => ({
    ...clip,
    frames: frames.length,
    duration,
    fps: frames.length > 1 ? (frames.length - 1) / duration : 0,
    pose: section.pose(frames),
    secondary: [],
    events: [],
  }));
  const still = posed();
  const deltas = ['ak', 'grenade'].map((name) => ({
    name,
    stand: section.pose([still.map((_, index) => ({ t: [0, 0, 0] as Point, q: index === BONE['wpn'] ? pitch(-0.2) : IDENTITY, s: 0 }))]),
    crouch: section.pose([still.map(() => ({ t: [0, 0, 0] as Point, q: IDENTITY, s: 0 }))]),
  }));
  const gun = { skeletonId: 2, frames: 1, duration: 0, fps: 0, additive: false,
    pose: section.constantTrack(GUN_BONES), secondary: [], events: [] };
  const idle = { name: 'mock_viewmodel_idle', skeletonId: 1, frames: 1, duration: 0, fps: 0, additive: false,
    pose: section.constantTrack(VIEW_BONES), secondary: [gun], events: [] };
  const weapons = WEAPONS.map(([item, name, poseClass, delta]) => ({
    item, name, poseClass, delta, fire: null, reload: null, model: `mock/${name}.vmdl`,
    worldActions: {}, viewmodelActions: { idle: idle.name },
  }));
  return section.container('VPKT', 3, { skeletons, clips: clipMembers, actionClips: [idle], deltas, weapons });
}

/** One rigid box per entry: bone, centre in model space at bind and size. */
type Box = readonly [bone: number, centre: Point, size: Point];

/** A 4x4 RGBA8 texture of one colour, alpha 255 unless `alpha`, with its 2x2 and 1x1 levels. */
function solid(colour: Point, alpha = 255) {
  return [4, 2, 1].map((edge) => ({
    width: edge,
    height: edge,
    data: Uint8Array.from({ length: edge * edge * 4 }, (_, index) => (index % 4 === 3 ? alpha : colour[index % 4]!)),
  }));
}

function boxModel(bones: readonly (readonly [string, number, Point])[], boxes: readonly Box[], colour: Point, metal: boolean,
  attach: readonly number[] | null, role: PlayerModelRole, modelPath: string, rig: string): ArrayBuffer {
  const positions: number[] = [];
  const normals: number[] = [];
  const uvs: number[] = [];
  const joints: number[] = [];
  const indices: number[] = [];
  for (const [bone, [cx, cy, cz], [sx, sy, sz]] of boxes) {
    for (let axis = 0; axis < 3; axis += 1) for (const sign of [-1, 1]) {
      const normal = [0, 0, 0];
      normal[axis] = sign;
      const u = [0, 0, 0];
      const v = [0, 0, 0];
      u[(axis + 1) % 3] = 1;
      v[(axis + 2) % 3] = 1;
      const first = positions.length / 3;
      for (const [a, b] of [[-1, -1], [1, -1], [1, 1], [-1, 1]] as const) {
        const corner = [0, 1, 2].map((index) => normal[index]! + a * u[index]! + b * v[index]!);
        positions.push(cx + (corner[0]! * sx) / 2, cy + (corner[1]! * sy) / 2, cz + (corner[2]! * sz) / 2);
        normals.push(...normal);
        uvs.push((a + 1) / 2, (b + 1) / 2);
        joints.push(bone, bone, bone, bone);
      }
      // Counter-clockwise seen from outside: u x v points along the normal only for a positive side.
      indices.push(...(sign > 0 ? [0, 1, 2, 0, 2, 3] : [0, 2, 1, 0, 3, 2]).map((corner) => first + corner));
    }
  }
  const vertexCount = positions.length / 3;
  const section = new Section();
  const skeleton = skeletonMember(section, bones);
  const world = bones.reduce<Point[]>((all, [, parent, [x, y, z]]) => {
    const [px, py, pz] = parent < 0 ? [0, 0, 0] : all[parent]!;
    all.push([px + x, py + y, pz + z]);
    return all;
  }, []);
  const inverseBinds = section.append(Float32Array.from(world.flatMap(([x, y, z]) => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, -x, -y, -z, 1])));
  const members = {
    positions: section.append(Float32Array.from(positions)),
    normals: section.append(Float32Array.from(normals)),
    uvs: section.append(Float32Array.from(uvs)),
    joints: section.append(Uint8Array.from(joints)),
    weights: section.append(Uint8Array.from({ length: vertexCount * 4 }, (_, index) => (index % 4 === 0 ? 255 : 0))),
    indices: { offset: section.append(Uint16Array.from(indices)), count: indices.length, width: 2 },
  };
  const texture = {
    encoding: 'rgba8',
    mips: solid(colour, metal ? 160 : 255).map(({ width, height, data }) => ({ width, height, offset: section.append(data), length: data.length })),
  };
  const attachments = attach === null ? [] : [
    { name: 'muzzle_flash', boneIndex: 0, localPosition: [23, 0, 0], localRotation: IDENTITY },
    { name: 'shell_eject', boneIndex: 0, localPosition: [4, -1, 1], localRotation: IDENTITY },
  ];
  if (bones[1]?.[0] === 'weapon_hand_l' && bones[2]?.[0] === 'weapon_hand_r') {
    attachments[0] = { name: 'muzzle_flash', boneIndex: 1, localPosition: [9, 0, 0], localRotation: IDENTITY };
    attachments.push({ name: 'muzzle_flash2', boneIndex: 2, localPosition: [9, 0, 0], localRotation: IDENTITY });
  }
  return section.container('VSKM', 5, {
    role, modelPath, rig, attachments,
    skeleton,
    inverseBinds,
    vertexCount,
    ...members,
    draws: [{ first: 0, count: indices.length, material: 0 }],
    materials: [{ texture: 0, normal: null, normalRoughnessInBlue: false, roughnessMetalness: null, metalnessRange: [0, 0], metalnessTransitionBias: 2, occlusion: null, anisotropicGloss: null, skinScattering: null,
      tint: [1, 1, 1], alpha: 'opaque', alphaCutoff: 0.5,
      additive: false, twoSided: false, metal: metal ? 'alpha' : 'none', label: null }],
    textures: [texture],
    attach,
  });
}

const BODY: readonly Box[] = [
  [BONE['pelvis']!, [0, 0, 40], [8, 14, 8]],
  [BONE['spine_0']!, [0, 0, 56], [9, 16, 24]],
  [BONE['head']!, [0, 0, 74], [8, 7, 9]],
  [BONE['arm_upper_L']!, [0, 9, 54], [4, 4, 20]],
  [BONE['arm_upper_R']!, [0, -9, 54], [4, 4, 20]],
  [BONE['leg_upper_L']!, [0, 5, 18], [5, 5, 36]],
  [BONE['leg_upper_R']!, [0, -5, 18], [5, 5, 36]],
];

/** The box man; agents of odd character definitions are tan, the others blue. */
export function mockAgentModel(character: number, role: PlayerModelRole = 'thirdperson'): ArrayBuffer {
  const firstPerson = role === 'firstperson';
  const arms: readonly Box[] = [[2, [9, -4, -5], [9, 3, 3]], [3, [20, -3, -5], [8, 3, 3]]];
  return boxModel(firstPerson ? VIEW_BONES : BONES, firstPerson ? arms : BODY,
    character % 2 === 1 ? [190, 160, 110] : [80, 110, 170], false, null,
    role, `mock/agent_${character}.vmdl`, firstPerson ? VIEWMODEL_RIG : WORLD_RIG);
}

/** One box gun for every item, along +X from its root bone `weapon` at the origin. */
export function mockWeaponModel(item = 7, role: PlayerModelRole = 'thirdperson'): ArrayBuffer {
  const identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  if (item === 2 && role === 'thirdperson') return boxModel(
    [['weapon', -1, [0, 0, 0]], ['weapon_hand_l', 0, [0, 4, 0]], ['weapon_hand_r', 0, [0, -4, 0]]],
    [[1, [4, 4, 0], [10, 2, 3]], [2, [4, -4, 0], [10, 2, 3]]],
    [60, 60, 64], true, identity, role, 'mock/elite.vmdl', 'mock/elite.vnmskel',
  );
  return boxModel(GUN_BONES, [[0, [10, 0, 0], [26, 2, 4]], [1, [2, 0, -3], [3, 2, 6]]],
    [60, 60, 64], true, identity, role, `mock/weapon_${item}.vmdl`, WEAPON_RIG);
}

