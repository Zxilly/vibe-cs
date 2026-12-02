import { t } from '@lingui/core/macro';

import {
  type AssetContainer, type AssetTexture, check, count, finite, flag, list, member, numbers, object, openAssetContainer, optional,
  text, within,
} from './assetContainer';

/*
 * The two player asset kinds of `crates/source-assets/src/player_assets/format.rs`: the kit (`VPKT` v2) and a skinned
 * model (`VSKM` v4), an agent or a weapon. Every array is a typed view straight on the received buffer.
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

/** The animation skeleton, its clips and the weapon table, one per installation. */
export interface PlayerKit {
  readonly skeleton: PlayerSkeleton;
  /** Each class has at least `idle` and `idleCrouch`. */
  readonly clips: readonly PlayerClip[];
  readonly actionClips: readonly WeaponActionClip[];
  readonly deltas: ReadonlyMap<string, PlayerDelta>;
  /** By item definition index. */
  readonly weapons: ReadonlyMap<number, PlayerWeapon>;
}

export type ModelLabel = 'statTrak' | 'statTrakKnife' | 'nameTag';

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
  /** Red-channel ambient occlusion in linear space. */
  readonly occlusion: number | null;
  /** Linear multiplier of the colour. */
  readonly tint: Triple;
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

const KIT_VERSION = 2;
const MODEL_VERSION = 4;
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
  check(bones.length > 0 && bones.length <= MAX_BONES && parents.length === bones.length);
  return { bones, parents, bind: pose(container, source['bind'], 1, bones.length) };
}

function nonNegative(value: unknown): number {
  const number = finite(value);
  check(number >= 0);
  return number;
}

function decodeKit(buffer: ArrayBuffer): PlayerKit {
  const container = openAssetContainer(buffer, 'VPKT', KIT_VERSION);
  const { manifest } = container;
  const kitSkeleton = skeleton(container, manifest['skeleton']);
  const bones = kitSkeleton.bones.length;

  const clips = list(manifest['clips']).map((value): PlayerClip => {
    const source = object(value);
    const motion = member(MOTIONS, source['motion']);
    const stance = motion !== 'run' && motion !== 'walk' && motion !== 'crouch';
    const direction = optional(source['direction'], (entry) => member(DIRECTIONS, entry));
    const speed = optional(source['speed'], nonNegative);
    check(stance === (direction === null) && stance === (speed === null));
    const frames = count(source['frames']);
    check(frames > 0);
    return {
      name: text(source['name']),
      poseClass: member(CLASSES, source['class']),
      motion,
      direction,
      duration: nonNegative(source['duration']),
      fps: nonNegative(source['fps']),
      speed,
      pose: pose(container, source['pose'], frames, bones),
    };
  });

  const actionClips = list(manifest['actionClips']).map((value): WeaponActionClip => {
    const source = object(value);
    const frames = count(source['frames']);
    const duration = nonNegative(source['duration']);
    const fps = nonNegative(source['fps']);
    check(frames > 1 && duration > 0 && fps > 0);
    return { name: text(source['name']), frames, duration, fps, additive: flag(source['additive']),
      pose: pose(container, source['pose'], frames, bones) };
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
  const weapons = new Map<number, PlayerWeapon>();
  for (const value of list(manifest['weapons'])) {
    const source = object(value);
    const weapon: PlayerWeapon = {
      item: within(source['item'], 0, 65_535),
      name: text(source['name']),
      poseClass: member(CLASSES, source['poseClass']),
      delta: optional(source['delta'], text),
      fire: optional(source['fire'], text),
      reload: optional(source['reload'], (value) => {
        const reload = object(value);
        return { stand: text(reload['stand']), crouch: text(reload['crouch']) };
      }),
      model: text(source['model']),
    };
    check((weapon.delta === null || deltas.has(weapon.delta)) && posed(weapon.poseClass, 'idle') && posed(weapon.poseClass, 'idleCrouch'));
    check((weapon.fire === null || actions.get(weapon.fire)?.additive === true)
      && (weapon.reload === null || (
        actions.get(weapon.reload.stand)?.additive === false && actions.get(weapon.reload.crouch)?.additive === false
      )));
    weapons.set(weapon.item, weapon);
  }
  return { skeleton: kitSkeleton, clips, actionClips, deltas, weapons };
}

function decodeModel(buffer: ArrayBuffer, kind: 'agent' | 'weapon'): SkinnedModel {
  const container = openAssetContainer(buffer, 'VSKM', MODEL_VERSION);
  const { manifest } = container;
  const modelSkeleton = skeleton(container, manifest['skeleton']);
  const bones = modelSkeleton.bones.length;
  const vertexCount = count(manifest['vertexCount']);
  check(vertexCount > 0);
  const joints = container.bytes(manifest['joints'], vertexCount * 4);
  check(joints.every((joint) => joint < bones));

  const indexSource = object(manifest['indices']);
  const indexCount = count(indexSource['count']);
  const width = indexSource['width'];
  check(width === 4 || (width === 2 && vertexCount <= MAX_SHORT_VERTICES));
  const indices = width === 2 ? container.uint16s(indexSource['offset'], indexCount) : container.uint32s(indexSource['offset'], indexCount);
  check(indexCount > 0 && indexCount % 3 === 0 && indices.every((index) => index < vertexCount));

  const textures = list(manifest['textures']).map((value) => container.texture(value, ENCODINGS));
  const textureIndex = (value: unknown, channels: 1 | 2 | 3) => {
    const index = within(value, 0, textures.length - 1);
    const encoding = textures[index]!.encoding;
    check((encoding !== 'r8' || channels === 1) && (encoding !== 'bc5' || channels <= 2));
    return index;
  };
  const materials = list(manifest['materials']).map((value): SkinnedMaterial => {
    const source = object(value);
    const normalRoughnessInBlue = flag(source['normalRoughnessInBlue']);
    const texture = optional(source['texture'], (index) => textureIndex(index, 3));
    const normal = optional(source['normal'], (index) => textureIndex(index, normalRoughnessInBlue ? 3 : 2));
    const roughnessMetalness = optional(source['roughnessMetalness'], (index) => textureIndex(index, 2));
    const metalnessRange = numbers(source['metalnessRange'], 2) as [number, number];
    const metalnessTransitionBias = nonNegative(source['metalnessTransitionBias']);
    const occlusion = optional(source['occlusion'], (index) => textureIndex(index, 1));
    const alpha = member(['opaque', 'test', 'blend'] as const, source['alpha']);
    const additive = flag(source['additive']);
    const metal = member(['none', 'alpha'] as const, source['metal']);
    const label = optional(source['label'], (label) => member(['statTrak', 'statTrakKnife', 'nameTag'] as const, label));
    const tint = numbers(source['tint'], 3) as unknown as Triple;
    const alphaCutoff = finite(source['alphaCutoff']);
    check(texture !== null || label === null);
    check(metalnessRange.every((value) => value >= 0 && value <= 1));
    check(!normalRoughnessInBlue || (normal !== null && roughnessMetalness === null));
    check(metal === 'none' || (texture !== null && (textures[texture]!.encoding === 'rgba8' || normalRoughnessInBlue)));
    check(tint.every((value) => value >= 0) && alphaCutoff >= 0 && alphaCutoff <= 1 && (!additive || alpha === 'blend'));
    return { texture, normal, normalRoughnessInBlue, roughnessMetalness, metalnessRange, metalnessTransitionBias,
      occlusion, tint, alpha, alphaCutoff, additive,
      twoSided: flag(source['twoSided']), metal, label };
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
export function readPlayerKit(buffer: ArrayBuffer): PlayerKit {
  try {
    return decodeKit(buffer);
  } catch {
    throw invalid();
  }
}

/** Read and check an agent or a weapon, which only a weapon's `attach` tells apart; anything malformed throws. */
export function readSkinnedModel(buffer: ArrayBuffer, kind: 'agent' | 'weapon'): SkinnedModel {
  try {
    return decodeModel(buffer, kind);
  } catch {
    throw invalid();
  }
}
