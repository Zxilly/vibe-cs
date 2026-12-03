import { t } from '@lingui/core/macro';

import {
  type AssetContainer, type AssetTexture, check, count, finite, flag, levelBytes, list, member, numbers, object, openAssetContainer, optional,
  text, within,
} from './assetContainer';

/*
 * VPKT v3 animation kits and VSKM v5 skinned models, as described in
 * crates/source-assets/src/player_assets/format.rs. Packed actions expand on first use.
 *
 * Positions are Source units with Z up; a model stands with its feet at the origin and faces +X. A quaternion is
 * `x, y, z, w`; a matrix is a column major 4x4.
 *
 * No Three imports: this module is loaded with the page, the renderer is not.
 */

export type PoseClass = 'rifle' | 'pistol' | 'knife';
export type PlayerMotion = 'idle' | 'idleCrouch' | 'run' | 'walk' | 'crouch'
  | 'jump' | 'jumpCrouch' | 'turnLeft' | 'turnRight'
  | 'plant' | 'plantCrouch' | 'defuse' | 'defuseCrouch' | 'flashed' | 'flashedCrouch' | 'death';
/** Where a gait moves relative to where the player faces: `n` forward, `e` to the right. */
export type PlayerDirection = 'n' | 'ne' | 'e' | 'se' | 's' | 'sw' | 'w' | 'nw';
export type PlayerTextureEncoding = 'bc1' | 'bc3' | 'bc5' | 'bc7' | 'rgba8' | 'r8';
export type PlayerTexture = AssetTexture<PlayerTextureEncoding>;
type Triple = readonly [number, number, number];
type Quaternion = readonly [number, number, number, number];
export type PlayerModelRole = 'firstperson' | 'thirdperson';

/** `frames x bones` transforms relative to the parent bone, frame after frame. */
export interface PlayerPose {
  readonly frames: number;
  /** Three per transform. */
  readonly translations: Float32Array;
  /** Four per transform, `x, y, z, w`. */
  readonly rotations: Float32Array;
  /** One uniform scale per transform. */
  readonly scales: Float32Array;
}

export interface PlayerSkeleton {
  readonly bones: readonly string[];
  /** -1 for a root; otherwise an earlier bone. */
  readonly parents: readonly number[];
  /** One frame. */
  readonly bind: PlayerPose;
}

export interface PlayerKitSkeleton extends PlayerSkeleton {
  readonly id: number;
  readonly path: string;
  /** Secondary rig ID to this rig's attachment bone index. */
  readonly secondaryMounts: ReadonlyMap<number, number>;
}

export interface PlayerClipEvent {
  readonly class: string;
  readonly name: string;
  /** Normalized clip phase. */
  readonly start: number;
  readonly duration: number;
  /** Native string fields, including sound or particle configuration and ID payloads. */
  readonly strings: Readonly<Record<string, string>>;
}

interface ClipMetadata {
  readonly secondary: readonly PlayerPoseTrack[];
  readonly events: readonly PlayerClipEvent[];
}

export interface PlayerClip {
  /** The source clip, such as `run_ne_rifle`. */
  readonly name: string;
  readonly poseClass: PoseClass;
  readonly motion: PlayerMotion;
  /** Null for the stances `idle` and `idleCrouch`. */
  readonly direction: PlayerDirection | null;
  /** Seconds from the first frame to the last. A gait loops over it: its last frame repeats its first. */
  readonly duration: number;
  /** `(frames - 1) / duration`, zero for a single frame. */
  readonly fps: number;
  /** Units per second a planted foot moves along the ground; null for the stances. */
  readonly speed: number | null;
  /** Over the kit's skeleton. */
  readonly pose: PlayerPose;
}

/**
 * One weapon animation folder's additive frames, one frame each over the kit's skeleton, added to the class pose:
 * `t = base.t + delta.t`, `q = base.q * delta.q`, `s = base.s + delta.s`.
 */
export interface PlayerDelta {
  /** Such as `ak`, from `idle_ak`. */
  readonly name: string;
  readonly stand: PlayerPose;
  readonly crouch: PlayerPose;
}

/** Native one-shot weapon motion on the world-model skeleton. */
export interface WeaponActionClip {
  readonly name: string;
  readonly frames: number;
  readonly duration: number;
  readonly fps: number;
  readonly additive: boolean;
  readonly pose: PlayerPose;
}

export interface PlayerPoseTrack extends Omit<WeaponActionClip, 'name'>, ClipMetadata {
  readonly skeletonId: number;
}

export interface NativeActionClip extends WeaponActionClip, PlayerPoseTrack {}

export interface PlayerWeapon {
  readonly item: number;
  /** Such as `weapon_ak47`. */
  readonly name: string;
  readonly poseClass: PoseClass;
  /** A key of `PlayerKit.deltas`. */
  readonly delta: string | null;
  readonly fire: string | null;
  readonly reload: { readonly stand: string; readonly crouch: string } | null;
  /** The model the weapon artifact is built from. */
  readonly model: string;
}

export interface NativePlayerWeapon extends PlayerWeapon {
  readonly worldActions: ReadonlyMap<string, string>;
  readonly viewmodelActions: ReadonlyMap<string, string>;
}

/** World playback data required by the player pose evaluator. */
export interface PlayerKit {
  readonly skeleton: PlayerSkeleton;
  /** Each class has at least `idle` and `idleCrouch`. */
  readonly clips: readonly PlayerClip[];
  readonly actionClips: readonly WeaponActionClip[];
  readonly deltas: ReadonlyMap<string, PlayerDelta>;
  /** By item definition index. */
  readonly weapons: ReadonlyMap<number, PlayerWeapon>;
}

/** The installed kit, with clip tracks identified by entries in the rig table. */
export interface NativePlayerKit extends PlayerKit {
  readonly skeletons: readonly PlayerKitSkeleton[];
  readonly skeleton: PlayerKitSkeleton;
  readonly viewmodelSkeleton: PlayerKitSkeleton;
  readonly clips: readonly (PlayerClip & ClipMetadata)[];
  readonly actionClips: readonly NativeActionClip[];
  readonly weapons: ReadonlyMap<number, NativePlayerWeapon>;
}

export type ModelLabel = 'statTrak' | 'statTrakKnife' | 'nameTag';

export type PlayerMaterialOpacity =
  | { readonly mode: 'constant'; readonly value: number }
  | { readonly mode: 'ironsightPower'; readonly exponent: number }
  | { readonly mode: 'ironsightScale'; readonly scale: number };

export interface SkinnedMaterial {
  /** sRGB colour; null is white. */
  readonly texture: number | null;
  /** Linear RG hemi-octahedral tangent normal in the weapon shader. */
  readonly normal: number | null;
  /** The liquid shader stores roughness in the normal texture's blue channel. */
  readonly normalRoughnessInBlue: boolean;
  /** Red roughness and green metalness, sampled in linear space. */
  readonly roughnessMetalness: number | null;
  readonly metalnessRange: readonly [number, number];
  readonly metalnessTransitionBias: number;
  readonly occlusion: number | null;
  readonly occlusionChannel: 'r' | 'b';
  /** Linear RGB coverage for holo, glitter and foil or gold. */
  readonly stickerFinishMaskIndex?: number;
  readonly anisotropicGloss?: number;
  readonly sphericalAnisotropy?: readonly [number, number, number, number];
  readonly skinScattering?: {
    readonly mask: number;
    readonly diffuseFalloff: number;
    readonly curvatureScale: number;
    readonly normalSoftness: Triple;
  };
  /** Linear multiplier of the colour. */
  readonly tint: Triple;
  /** Linear RGB sheen tint and its authored intensity. */
  readonly sheen?: readonly [number, number, number, number];
  readonly distanceContrast?: { readonly exposure: number; readonly averageAlbedo: Triple };
  readonly eyes?: {
    readonly albedo: number;
    readonly mask: number;
    readonly radius: number;
    readonly irisSize: number;
    readonly pupilSize: number;
    readonly hueShift: number;
    readonly saturation: number;
    readonly walleye: readonly [number, number];
    readonly pointAtTarget: boolean;
  };
  readonly opacity?: PlayerMaterialOpacity;
  readonly unlit?: boolean;
  /** `test` draws where alpha reaches `alphaCutoff`. */
  readonly alpha: 'opaque' | 'test' | 'blend';
  readonly alphaCutoff: number;
  /** A `blend` that adds its colour, scaled by alpha. */
  readonly additive: boolean;
  readonly twoSided: boolean;
  /** `alpha`: the colour texture's alpha is metalness. */
  readonly metal: 'none' | 'alpha';
  readonly label: ModelLabel | null;
}

export interface SkinnedDraw {
  /** Index ranges, multiples of three. */
  readonly first: number;
  readonly count: number;
  readonly material: number;
}

/**
 * An agent or a weapon: one vertex list, one index list and draws over ranges of it. A vertex is placed at
 * `sum(weight * world(joint) * inverseBind(joint) * position)` over its four joints.
 */
export interface SkinnedModel {
  readonly role: PlayerModelRole;
  readonly modelPath: string;
  readonly rig: string | null;
  readonly attachments: ReadonlyMap<string, ModelAttachment>;
  /** The model's own bones; the kit's clips pose those of the same name. */
  readonly skeleton: PlayerSkeleton;
  /** Sixteen per bone, column major: from model space at bind into the bone's space. */
  readonly inverseBinds: Float32Array;
  readonly vertexCount: number;
  /** Three per vertex, at bind. */
  readonly positions: Float32Array;
  /** Three per vertex, smooth. */
  readonly normals: Float32Array;
  /** Two per vertex. */
  readonly uvs: Float32Array;
  /** Four bones of this skeleton per vertex. */
  readonly joints: Uint8Array;
  /** Four unsigned normalised weights per vertex. */
  readonly weights: Uint8Array;
  /** Counter-clockwise front faces. */
  readonly indices: Uint16Array | Uint32Array;
  readonly draws: readonly SkinnedDraw[];
  readonly materials: readonly SkinnedMaterial[];
  readonly textures: readonly PlayerTexture[];
  /**
   * A weapon's inverse bind world matrix of its root bone `weapon`, column major:
   * `weaponToPlayer = world(player bone 'wpn') x attach`. Null on an agent.
   */
  readonly attach: readonly number[] | null;
}

export interface ModelAttachment {
  readonly name: string;
  readonly boneIndex: number;
  readonly localPosition: Triple;
  readonly localRotation: Quaternion;
}

const KIT_VERSION = 3;
const MODEL_VERSION = 5;
const MAX_ASSET_BYTES = 64 * 1024 * 1024;
const MAX_DECODED_TEXTURE_BYTES = 192 * 1024 * 1024;
const MAX_FRAMES = 4096;
const MAX_TRACK_SAMPLES = 8_000_000;
const WORLD_RIG = 'animation/skeletons/characters/worldmodel.vnmskel';
const VIEWMODEL_RIG = 'animation/skeletons/characters/viewmodel.vnmskel';
/** Joints are bytes. */
const MAX_BONES = 256;
/** Index 65535 restarts a primitive in WebGL2. */
const MAX_SHORT_VERTICES = 65_535;
const ENCODINGS: readonly PlayerTextureEncoding[] = ['bc1', 'bc3', 'bc5', 'bc7', 'rgba8', 'r8'];
const CLASSES: readonly PoseClass[] = ['rifle', 'pistol', 'knife'];
const MOTIONS: readonly PlayerMotion[] = [
  'idle', 'idleCrouch', 'run', 'walk', 'crouch', 'jump', 'jumpCrouch', 'turnLeft', 'turnRight',
  'plant', 'plantCrouch', 'defuse', 'defuseCrouch', 'flashed', 'flashedCrouch', 'death',
];
const DIRECTIONS: readonly PlayerDirection[] = ['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw'];
const ROLES: readonly PlayerModelRole[] = ['firstperson', 'thirdperson'];

function pose(container: AssetContainer, value: unknown, frames: number, bones: number): PlayerPose {
  const source = object(value);
  const transforms = frames * bones;
  return {
    frames,
    translations: container.float32s(source['translations'], transforms * 3),
    rotations: container.float32s(source['rotations'], transforms * 4),
    scales: container.float32s(source['scales'], transforms),
  };
}

function skeleton(container: AssetContainer, value: unknown): PlayerSkeleton {
  const source = object(value);
  const bones = list(source['bones']).map(text);
  const parents = list(source['parents']).map((parent, index) => {
    check(Number.isSafeInteger(parent) && (parent === -1 || (parent as number) >= 0 && (parent as number) < index));
    return parent as number;
  });
  check(bones.length > 0 && bones.length <= MAX_BONES && parents.length === bones.length
    && bones.every((name) => name.length > 0) && new Set(bones).size === bones.length);
  return { bones, parents, bind: pose(container, source['bind'], 1, bones.length) };
}

function nonNegative(value: unknown): number {
  const number = finite(value);
  check(number >= 0);
  return number;
}

function boundedText(value: unknown, max: number): string {
  const string = text(value);
  check(string.length > 0 && string.length <= max);
  return string;
}

function clipEvent(value: unknown): PlayerClipEvent {
  const source = object(value);
  const start = nonNegative(source['start']);
  const duration = nonNegative(source['duration']);
  check(start <= 1 && duration <= 1 && start + duration <= 1.000_01);
  const fields = Object.entries(object(source['strings']));
  check(fields.length <= 64);
  const strings: Record<string, string> = Object.create(null);
  for (const [key, value] of fields) {
    boundedText(key, 128);
    const field = text(value);
    check(field.length <= 1024);
    strings[key] = field;
  }
  return { class: boundedText(source['class'], 128), name: boundedText(source['name'], 1024), start, duration, strings };
}

/** One flag byte per bone followed by constant f32s or a range and u16 samples. */
function packedPose(container: AssetContainer, value: unknown, frames: number, bones: number): () => PlayerPose {
  const source = object(value);
  const length = within(source['length'], bones * 33, bones * (65 + frames * 16));
  const bytes = container.bytes(source['offset'], length);
  const data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const visit = (write?: (bone: number, channel: number, frame: number, value: number) => void) => {
    let offset = 0;
    for (let bone = 0; bone < bones; bone += 1) {
      const flags = data.getUint8(offset++);
      for (let channel = 0; channel < 8; channel += 1) {
        const min = finite(data.getFloat32(offset, true));
        offset += 4;
        if ((flags & (1 << channel)) === 0) {
          if (write !== undefined) for (let frame = 0; frame < frames; frame += 1) write(bone, channel, frame, min);
          continue;
        }
        const range = data.getFloat32(offset, true);
        offset += 4;
        check(frames > 1 && range > 0 && Number.isFinite(Math.fround(min + range)) && offset + frames * 2 <= length);
        if (write !== undefined) {
          for (let frame = 0; frame < frames; frame += 1) {
            write(bone, channel, frame, min + range * (data.getUint16(offset + frame * 2, true) / 65_535));
          }
        }
        offset += frames * 2;
      }
    }
    check(offset === length);
  };
  visit();
  let cached: PlayerPose | undefined;
  return () => {
    if (cached !== undefined) return cached;
    const transforms = frames * bones;
    const translations = new Float32Array(transforms * 3);
    const rotations = new Float32Array(transforms * 4);
    const scales = new Float32Array(transforms);
    visit((bone, channel, frame, value) => {
      const index = frame * bones + bone;
      if (channel < 3) translations[index * 3 + channel] = value;
      else if (channel < 7) rotations[index * 4 + channel - 3] = value;
      else scales[index] = value;
    });
    cached = { frames, translations, rotations, scales };
    return cached;
  };
}

function decodeKit(buffer: ArrayBuffer): NativePlayerKit {
  check(buffer.byteLength <= MAX_ASSET_BYTES);
  const container = openAssetContainer(buffer, 'VPKT', KIT_VERSION);
  const { manifest } = container;
  const rigs = list(manifest['skeletons']);
  check(rigs.length >= 2 && rigs.length <= 256);
  const paths = new Set<string>();
  const skeletons = rigs.map((value, id): PlayerKitSkeleton => {
    const source = object(value);
    const path = text(source['path']);
    check(path.endsWith('.vnmskel') && !paths.has(path));
    paths.add(path);
    const rig = skeleton(container, value);
    const secondaryMounts = new Map<number, number>();
    for (const [key, value] of Object.entries(object(source['secondaryMounts']))) {
      const child = within(Number(key), 2, rigs.length - 1);
      check(key === String(child) && child !== id);
      secondaryMounts.set(child, within(value, 0, rig.bones.length - 1));
    }
    return { ...rig, id, path, secondaryMounts };
  });
  const kitSkeleton = skeletons[0]!;
  const viewmodelSkeleton = skeletons[1]!;
  check(kitSkeleton.path === WORLD_RIG && viewmodelSkeleton.path === VIEWMODEL_RIG);
  const bones = kitSkeleton.bones.length;
  let decodedSamples = 0;

  const metadata = (source: ReturnType<typeof object>, depth: number): ClipMetadata => {
    const secondary = list(source['secondary']);
    const events = list(source['events']);
    check(secondary.length <= 16 && events.length <= 512);
    return { secondary: secondary.map((value) => track(object(value), depth + 1)), events: events.map(clipEvent) };
  };
  const track = (source: ReturnType<typeof object>, depth: number): PlayerPoseTrack => {
    check(depth <= 4);
    const skeletonId = within(source['skeletonId'], depth === 0 ? 0 : 2, depth === 0 ? 1 : skeletons.length - 1);
    const rig = skeletons[skeletonId]!;
    const frames = within(source['frames'], 1, MAX_FRAMES);
    const duration = nonNegative(source['duration']);
    const fps = nonNegative(source['fps']);
    check(frames === 1 ? fps === 0 : duration > 0 && fps > 0);
    decodedSamples += frames * rig.bones.length;
    check(decodedSamples <= MAX_TRACK_SAMPLES);
    const getPose = packedPose(container, source['pose'], frames, rig.bones.length);
    return { skeletonId, frames, duration, fps, additive: flag(source['additive']),
      get pose() { return getPose(); }, ...metadata(source, depth) };
  };

  const clips = list(manifest['clips']).map((value): PlayerClip & ClipMetadata => {
    const source = object(value);
    const motion = member(MOTIONS, source['motion']);
    const stance = motion !== 'run' && motion !== 'walk' && motion !== 'crouch';
    const direction = optional(source['direction'], (entry) => member(DIRECTIONS, entry));
    const speed = optional(source['speed'], nonNegative);
    check(stance === (direction === null) && stance === (speed === null));
    const frames = within(source['frames'], 1, MAX_FRAMES);
    return {
      name: boundedText(source['name'], 1024),
      poseClass: member(CLASSES, source['class']),
      motion,
      direction,
      duration: nonNegative(source['duration']),
      fps: nonNegative(source['fps']),
      speed,
      pose: pose(container, source['pose'], frames, bones),
      ...metadata(source, 0),
    };
  });

  const actionClips = list(manifest['actionClips']).map((value): NativeActionClip => {
    const source = object(value);
    return Object.assign(track(source, 0), { name: boundedText(source['name'], 1024) });
  });
  const actions = new Map(actionClips.map((clip) => [clip.name, clip]));
  check(actions.size === actionClips.length);

  const deltas = new Map<string, PlayerDelta>();
  for (const value of list(manifest['deltas'])) {
    const source = object(value);
    const name = text(source['name']);
    check(!deltas.has(name));
    deltas.set(name, { name, stand: pose(container, source['stand'], 1, bones), crouch: pose(container, source['crouch'], 1, bones) });
  }

  const posed = (poseClass: PoseClass, motion: PlayerMotion) => clips.some((clip) => clip.poseClass === poseClass && clip.motion === motion);
  const bindings = (value: unknown, rig: number): ReadonlyMap<string, string> => {
    return new Map(Object.entries(object(value)).map(([action, reference]) => {
      const name = text(reference);
      check(action.length > 0 && actions.get(name)?.skeletonId === rig);
      return [action, name];
    }));
  };
  const weapons = new Map<number, NativePlayerWeapon>();
  for (const value of list(manifest['weapons'])) {
    const source = object(value);
    const weapon: NativePlayerWeapon = {
      item: within(source['item'], 0, 65_535),
      name: text(source['name']),
      poseClass: member(CLASSES, source['poseClass']),
      delta: optional(source['delta'], text),
      fire: optional(source['fire'], text),
      reload: optional(source['reload'], (value) => {
        const reload = object(value);
        return { stand: text(reload['stand']), crouch: text(reload['crouch']) };
      }),
      worldActions: bindings(source['worldActions'], 0),
      viewmodelActions: bindings(source['viewmodelActions'], 1),
      model: text(source['model']),
    };
    check((weapon.delta === null || deltas.has(weapon.delta)) && posed(weapon.poseClass, 'idle') && posed(weapon.poseClass, 'idleCrouch'));
    const worldAction = (name: string, additive: boolean) => {
      const clip = actions.get(name);
      return clip?.skeletonId === 0 && clip.additive === additive;
    };
    check(!weapons.has(weapon.item));
    check((weapon.fire === null || worldAction(weapon.fire, true))
      && (weapon.reload === null || (
        worldAction(weapon.reload.stand, false) && worldAction(weapon.reload.crouch, false)
      )));
    weapons.set(weapon.item, weapon);
  }
  return { skeleton: kitSkeleton, skeletons, viewmodelSkeleton, clips, actionClips, deltas, weapons };
}

/** Decode one raw LZ4 block into the exact size of its RGBA8 upload. */
function decompressLevel(source: Uint8Array, length: number): Uint8Array<ArrayBuffer> {
  const target = new Uint8Array(length);
  let input = 0;
  let output = 0;
  const runLength = (start: number) => {
    let size = start;
    if (start === 15) {
      let extra: number;
      do {
        check(input < source.length);
        extra = source[input++]!;
        size += extra;
      } while (extra === 255);
    }
    return size;
  };
  while (input < source.length) {
    const token = source[input++]!;
    const literals = runLength(token >> 4);
    check(input + literals <= source.length && output + literals <= target.length);
    if (literals >= 16) {
      target.set(source.subarray(input, input + literals), output);
      input += literals;
      output += literals;
    } else {
      const limit = input + literals;
      while (input < limit) target[output++] = source[input++]!;
    }
    if (input === source.length) break;
    check(input + 2 <= source.length);
    const distance = source[input]! | (source[input + 1]! << 8);
    input += 2;
    const end = output + runLength(token & 15) + 4;
    check(distance > 0 && distance <= output && end <= target.length);
    if (end - output >= 32 && distance >= end - output) {
      target.copyWithin(output, output - distance, end - distance);
      output = end;
    } else {
      for (; output < end; output += 1) target[output] = target[output - distance]!;
    }
  }
  check(output === target.length);
  return target;
}

function decodeModel(buffer: ArrayBuffer, kind: 'agent' | 'weapon', expectedRole: PlayerModelRole): SkinnedModel {
  check(buffer.byteLength <= MAX_ASSET_BYTES);
  const container = openAssetContainer(buffer, 'VSKM', MODEL_VERSION);
  const { manifest } = container;
  const modelSkeleton = skeleton(container, manifest['skeleton']);
  const bones = modelSkeleton.bones.length;
  const role = member(ROLES, manifest['role']);
  const modelPath = text(manifest['modelPath']);
  const rig = optional(manifest['rig'], text);
  check(role === expectedRole && modelPath.endsWith('.vmdl') && (rig === null || rig.endsWith('.vnmskel')));
  check(kind === 'weapon' || role === 'thirdperson' || rig === VIEWMODEL_RIG);
  const attachmentEntries = list(manifest['attachments']);
  check(attachmentEntries.length <= 512);
  const attachments = new Map<string, ModelAttachment>();
  for (const value of attachmentEntries) {
    const entry = object(value);
    const name = text(entry['name']);
    check(name.length > 0 && !attachments.has(name));
    attachments.set(name, {
      name,
      boneIndex: within(entry['boneIndex'], 0, bones - 1),
      localPosition: numbers(entry['localPosition'], 3) as unknown as Triple,
      localRotation: numbers(entry['localRotation'], 4) as unknown as Quaternion,
    });
  }
  const vertexCount = count(manifest['vertexCount']);
  check(vertexCount > 0 && vertexCount <= buffer.byteLength / 12);
  const joints = container.bytes(manifest['joints'], vertexCount * 4);
  check(joints.every((joint) => joint < bones));

  const indexSource = object(manifest['indices']);
  const indexCount = count(indexSource['count']);
  const width = indexSource['width'];
  check(width === 4 || (width === 2 && vertexCount <= MAX_SHORT_VERTICES));
  const indices = width === 2 ? container.uint16s(indexSource['offset'], indexCount) : container.uint32s(indexSource['offset'], indexCount);
  check(indexCount > 0 && indexCount % 3 === 0 && indices.every((index) => index < vertexCount));

  const maxEdge = role === 'thirdperson' ? 512 : kind === 'agent' ? 1024 : 2048;
  let decodedBytes = 0;
  const textures: AssetTexture<PlayerTextureEncoding>[] = [];
  for (const value of list(manifest['textures'])) {
    const texture = object(value);
    const encoding = member(ENCODINGS, texture['encoding']);
    const mips = list(texture['mips']).map((entry, level) => {
      const mip = object(entry);
      const width = within(mip['width'], 1, maxEdge);
      const height = within(mip['height'], 1, maxEdge);
      const length = levelBytes(encoding, width, height);
      decodedBytes += length;
      check(mip['length'] === length && decodedBytes <= MAX_DECODED_TEXTURE_BYTES);
      if (mip['lz4Length'] === undefined) {
        check(mip['xorTexture'] === undefined);
        return { width, height, data: container.bytes(mip['offset'], length) };
      }
      check(kind === 'weapon' && encoding === 'rgba8');
      const packed = container.bytes(mip['offset'], within(mip['lz4Length'], 1, length - 1));
      const data = decompressLevel(packed, length);
      if (mip['xorTexture'] !== undefined) {
        const base = textures[within(mip['xorTexture'], 0, textures.length - 1)]!;
        const matching = base.mips[level];
        check(base.encoding === encoding && matching?.width === width && matching.height === height);
        const words = new Uint32Array(data.buffer);
        const baseWords = new Uint32Array(matching.data.buffer, matching.data.byteOffset, words.length);
        for (let offset = 0; offset < words.length; offset += 1) words[offset] = words[offset]! ^ baseWords[offset]!;
      }
      return { width, height, data };
    });
    check(mips.length > 0);
    textures.push({ encoding, mips });
  }
  const textureIndex = (value: unknown, channels: 1 | 2 | 3) => {
    const index = within(value, 0, textures.length - 1);
    const encoding = textures[index]!.encoding;
    check((encoding !== 'r8' || channels === 1) && (encoding !== 'bc5' || channels <= 2));
    return index;
  };
  const rawMaterials = list(manifest['materials']);
  const finishMasks = new Map<number, number>();
  if (manifest['stickerFinishMasks'] !== undefined) {
    check(kind === 'weapon');
    for (const value of list(manifest['stickerFinishMasks'])) {
      const slot = object(value);
      const material = within(slot['material'], 0, rawMaterials.length - 1);
      const texture = textureIndex(slot['texture'], 3);
      check(!finishMasks.has(material) && textures[texture]!.encoding === 'rgba8');
      finishMasks.set(material, texture);
    }
  }
  const materials = rawMaterials.map((value, index): SkinnedMaterial => {
    const source = object(value);
    const normalRoughnessInBlue = flag(source['normalRoughnessInBlue']);
    const texture = optional(source['texture'], (index) => textureIndex(index, 3));
    const normal = optional(source['normal'], (index) => textureIndex(index, normalRoughnessInBlue ? 3 : 2));
    const roughnessMetalness = optional(source['roughnessMetalness'], (index) => textureIndex(index, 2));
    const metalnessRange = numbers(source['metalnessRange'], 2) as [number, number];
    const metalnessTransitionBias = nonNegative(source['metalnessTransitionBias']);
    const occlusion = optional(source['occlusion'], (index) => textureIndex(index, 1));
    const occlusionChannel = occlusion !== null && occlusion === roughnessMetalness ? 'b' : 'r';
    check(occlusionChannel === 'r' || textures[occlusion!]!.encoding === 'rgba8');
    const alpha = member(['opaque', 'test', 'blend'] as const, source['alpha']);
    const sheen = optional(source['sheen'] ?? null, (value) => {
      const channels = numbers(value, 4) as [number, number, number, number];
      check(channels.every((channel) => channel >= 0));
      return channels;
    });
    const distanceContrast = optional(source['distanceContrast'] ?? null, (value) => {
      const contrast = object(value);
      const averageAlbedo = numbers(contrast['averageAlbedo'], 3) as unknown as Triple;
      check(averageAlbedo.every((channel) => channel >= 0));
      return { exposure: nonNegative(contrast['exposure']), averageAlbedo };
    });
    const opacity = optional(source['opacity'] ?? null, (value): PlayerMaterialOpacity => {
      check(alpha === 'blend');
      const expression = object(value);
      const mode = member(['constant', 'ironsightPower', 'ironsightScale'] as const, expression['mode']);
      switch (mode) {
        case 'constant': return { mode, value: nonNegative(expression['value']) };
        case 'ironsightPower': return { mode, exponent: nonNegative(expression['exponent']) };
        case 'ironsightScale': return { mode, scale: nonNegative(expression['scale']) };
      }
    });
    const eyes = optional(source['eyes'] ?? null, (value) => {
      const eye = object(value);
      return {
        albedo: textureIndex(eye['albedo'], 3), mask: textureIndex(eye['mask'], 2),
        radius: nonNegative(eye['radius']), irisSize: nonNegative(eye['irisSize']),
        pupilSize: nonNegative(eye['pupilSize']), hueShift: finite(eye['hueShift']),
        saturation: nonNegative(eye['saturation']), walleye: numbers(eye['walleye'], 2) as [number, number],
        pointAtTarget: flag(eye['pointAtTarget']),
      };
    });
    const unlit = source['unlit'] === undefined ? false : flag(source['unlit']);
    const additive = flag(source['additive']);
    const metal = member(['none', 'alpha'] as const, source['metal']);
    const label = optional(source['label'], (label) => member(['statTrak', 'statTrakKnife', 'nameTag'] as const, label));
    const stickerFinishMaskIndex = finishMasks.get(index);
    check(stickerFinishMaskIndex === undefined || (alpha === 'opaque' && label === null && !normalRoughnessInBlue));
    const anisotropicGloss = optional(source['anisotropicGloss'] ?? null, (index) => textureIndex(index, 2));
    const sphericalAnisotropy = optional(source['sphericalAnisotropy'] ?? null, (value) => {
      check(anisotropicGloss !== null);
      return numbers(value, 4) as [number, number, number, number];
    });
    const skinScattering = optional(source['skinScattering'] ?? null, (value) => {
      const skin = object(value);
      const mask = textureIndex(skin['mask'], 3);
      const diffuseFalloff = textureIndex(skin['diffuseFalloff'], 3);
      const curvatureScale = nonNegative(skin['curvatureScale']);
      const normalSoftness = numbers(skin['normalSoftness'], 3) as unknown as Triple;
      check(normalSoftness.every((value) => value >= 0 && value <= 1));
      return { mask, diffuseFalloff, curvatureScale, normalSoftness };
    });
    const tint = numbers(source['tint'], 3) as unknown as Triple;
    const alphaCutoff = finite(source['alphaCutoff']);
    check(texture !== null || label === null);
    check(metalnessRange.every((value) => value >= 0 && value <= 1));
    check(!normalRoughnessInBlue || (normal !== null && roughnessMetalness === null));
    check(metal === 'none' || (texture !== null && (textures[texture]!.encoding === 'rgba8' || normalRoughnessInBlue)));
    check(tint.every((value) => value >= 0) && alphaCutoff >= 0 && alphaCutoff <= 1 && (!additive || alpha === 'blend'));
    return { texture, normal, normalRoughnessInBlue, roughnessMetalness, metalnessRange, metalnessTransitionBias,
      occlusion, occlusionChannel, tint, alpha, alphaCutoff, additive,
      twoSided: flag(source['twoSided']), metal, label,
      ...(sheen === null ? {} : { sheen }),
      ...(distanceContrast === null ? {} : { distanceContrast }),
      ...(opacity === null ? {} : { opacity }),
      ...(eyes === null ? {} : { eyes }),
      ...(unlit ? { unlit } : {}),
      ...(stickerFinishMaskIndex === undefined ? {} : { stickerFinishMaskIndex }),
      ...(anisotropicGloss === null ? {} : { anisotropicGloss }),
      ...(sphericalAnisotropy === null ? {} : { sphericalAnisotropy }),
      ...(skinScattering === null ? {} : { skinScattering }),
    };
  });
  const draws = list(manifest['draws']).map((value): SkinnedDraw => {
    const source = object(value);
    const draw = { first: count(source['first']), count: count(source['count']), material: count(source['material']) };
    check(draw.count > 0 && draw.first % 3 === 0 && draw.count % 3 === 0 && draw.first + draw.count <= indexCount);
    check(draw.material < materials.length);
    return draw;
  });
  const attach = optional(manifest['attach'], (value) => numbers(value, 16));
  check(draws.length > 0 && (attach !== null) === (kind === 'weapon'));

  return {
    role,
    modelPath,
    rig,
    attachments,
    skeleton: modelSkeleton,
    inverseBinds: container.float32s(manifest['inverseBinds'], bones * 16),
    vertexCount,
    positions: container.float32s(manifest['positions'], vertexCount * 3),
    normals: container.float32s(manifest['normals'], vertexCount * 3),
    uvs: container.float32s(manifest['uvs'], vertexCount * 2),
    joints,
    weights: container.bytes(manifest['weights'], vertexCount * 4),
    indices,
    draws,
    materials,
    textures,
    attach,
  };
}

function invalid(): Error {
  return new Error(t`玩家模型文件无效，请重新生成。`);
}

/** Read and check a kit; anything malformed throws. */
export function readPlayerKit(buffer: ArrayBuffer): NativePlayerKit {
  try {
    return decodeKit(buffer);
  } catch {
    throw invalid();
  }
}

/** Read and check an agent or a weapon, which only a weapon's `attach` tells apart; anything malformed throws. */
export function readSkinnedModel(buffer: ArrayBuffer, kind: 'agent' | 'weapon', role: PlayerModelRole = 'thirdperson'): SkinnedModel {
  try {
    return decodeModel(buffer, kind, role);
  } catch {
    throw invalid();
  }
}
