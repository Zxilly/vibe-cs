/**
 * Player models drawn by one renderer: agents skinned to the pose of `playerPose.ts`, holding their weapons, lit by
 * the map's sun and tone curve, and the same weapons as props: grenades in flight and the C4 on the ground. GPU
 * resources are per renderer, made once per model and shared by every player and prop showing it; the decoded arrays
 * are shared with other renderers.
 */
import {
  AdditiveBlending, Bone, BufferAttribute, BufferGeometry, Color, DetachedBindMode, DoubleSide, FrontSide, Group, Matrix4, Mesh,
  MeshBasicMaterial, NormalBlending, Skeleton, SkinnedMesh, Vector3, Vector4, type IUniform, type Object3D, type Texture,
} from 'three';

import type { MapLighting } from '../../data/mapSceneBinary';
import { weaponAssetKey } from '../../data/playerAssets';
import type { PlayerKit, SkinnedMaterial, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { tonemapCurve } from './mapSceneMath';
import { TONEMAP } from './mapSceneShaders';
import { createTexture, textureExtension } from './mapSceneTextures';
import { playerCharacter, playerWeaponKey } from './playerLooks';
import {
  createPoseRig, motionAt, playerMotion, PoseBuffers, posePlayer, poseTarget, skinMatrices, weaponMatrix, type PlayerMotion, type PoseRig,
  type PoseTarget,
} from './playerPose';
import { sourcePoint } from './sceneMath';

/** Light a player receives besides the sun, in the map's linear units: no probe data reaches a moving actor. */
const AMBIENT = 0.45;
/** What a fully metallic texel reflects of its colour, standing in for an environment map. */
const ENVIRONMENT = 0.4;
/** Without a map: a sun from above and behind the default view, no tone curve. */
const DEFAULT_SUN_DIRECTION = [-0.45, 0.35, 0.82] as const;
const DEFAULT_SUN_COLOR = [0.8, 0.78, 0.74] as const;

/** Everything a settled `usePlayerAssets` loaded; a null model failed to load. */
export interface PlayerModels {
  readonly kit: PlayerKit;
  readonly agents: ReadonlyMap<number, SkinnedModel | null>;
  readonly weapons: ReadonlyMap<string, SkinnedModel | null>;
}

const VERTEX_PARS = 'varying vec3 vPlayerNormal;\n';
const VERTEX_NORMAL = `
#include <worldpos_vertex>
#ifdef USE_SKINNING
  vPlayerNormal = mat3(modelMatrix) * objectNormal;
#else
  vPlayerNormal = mat3(modelMatrix) * normal;
#endif
`;
const FRAGMENT_PARS = `${TONEMAP}
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform float playerAmbient;
uniform float playerEnvironment;
varying vec3 vPlayerNormal;
`;
// A metal texture's alpha is metalness, never coverage.
const FRAGMENT_ALBEDO = `
#include <map_fragment>
#ifdef PLAYER_METAL
  float playerMetal = diffuseColor.a / opacity;
  diffuseColor.a = opacity;
#else
  float playerMetal = 0.0;
#endif
`;
const FRAGMENT_OUTPUT = `
vec3 playerNormal = normalize(vPlayerNormal);
#ifdef DOUBLE_SIDED
  playerNormal *= gl_FrontFacing ? 1.0 : -1.0;
#endif
float playerBare = 1.0 - playerMetal;
outgoingLight *= (playerBare * playerBare + playerEnvironment * playerMetal)
  * (vec3(playerAmbient) + sunColor * max(dot(playerNormal, sunDirection), 0.0));
outgoingLight = mapTonemap(outgoingLight);
#include <opaque_fragment>
`;

type Uniforms = Record<string, IUniform>;

function createMaterial(source: SkinnedMaterial, texture: Texture | null, uniforms: Uniforms): MeshBasicMaterial {
  const blended = source.alpha === 'blend';
  const material = new MeshBasicMaterial({
    map: texture,
    color: new Color(...source.tint),
    side: source.twoSided ? DoubleSide : FrontSide,
    transparent: blended,
    depthWrite: !blended,
    alphaTest: source.alpha === 'test' ? source.alphaCutoff : 0,
    blending: source.additive ? AdditiveBlending : NormalBlending,
  });
  material.defines = source.metal === 'alpha' ? { PLAYER_ACTOR: '', PLAYER_METAL: '' } : { PLAYER_ACTOR: '' };
  material.onBeforeCompile = (shader) => {
    Object.assign(shader.uniforms, uniforms);
    shader.vertexShader = VERTEX_PARS + shader.vertexShader.replace('#include <worldpos_vertex>', VERTEX_NORMAL);
    shader.fragmentShader = FRAGMENT_PARS + shader.fragmentShader
      .replace('#include <map_fragment>', FRAGMENT_ALBEDO)
      .replace('#include <opaque_fragment>', FRAGMENT_OUTPUT);
  };
  // One source; Three keys the variants by defines, skinning and map.
  material.customProgramCacheKey = () => 'player-actor';
  return material;
}

/** One model's upload: shared by every figure that shows it. */
interface ModelResources {
  readonly geometry: BufferGeometry;
  readonly materials: readonly MeshBasicMaterial[];
  readonly textures: readonly Texture[];
}

/** Source axes (Z up) to the scene's (Y up), for a model placed inside. */
function sourceFrame(): Group {
  const frame = new Group();
  frame.rotation.x = -Math.PI / 2;
  return frame;
}

/** One player's figure: turned to the player's yaw, its model standing in Source axes inside. */
export class PlayerFigure {
  /** Turned about the vertical by the player's yaw. */
  readonly root = new Group();
  private readonly frame = sourceFrame();
  agent: { readonly model: SkinnedModel; readonly mesh: SkinnedMesh; readonly target: PoseTarget; readonly skin: Float32Array } | null = null;
  weapon: { readonly model: SkinnedModel; readonly mesh: Mesh } | null = null;

  constructor() {
    this.root.add(this.frame);
  }

  wear(model: SkinnedModel, resources: ModelResources, rig: PoseRig): NonNullable<PlayerFigure['agent']> {
    if (this.agent?.model === model) return this.agent;
    this.undress();
    const bones = model.skeleton.bones.map(() => new Bone());
    const skeleton = new Skeleton(bones, bones.map(() => new Matrix4()));
    const mesh = new SkinnedMesh(resources.geometry, resources.materials as MeshBasicMaterial[]);
    mesh.bindMode = DetachedBindMode;
    mesh.bind(skeleton, new Matrix4());
    // Posed far from its bind bounds; a figure is small and always near the camera's interest.
    mesh.frustumCulled = false;
    this.frame.add(mesh);
    this.agent = { model, mesh, target: poseTarget(rig, model), skin: new Float32Array(bones.length * 16) };
    return this.agent;
  }

  hold(model: SkinnedModel | null, resources: ModelResources | null): Mesh | null {
    if (this.weapon !== null && this.weapon.model !== model) { this.frame.remove(this.weapon.mesh); this.weapon = null; }
    if (model === null || resources === null) return null;
    if (this.weapon === null) {
      const mesh = new Mesh(resources.geometry, resources.materials as MeshBasicMaterial[]);
      mesh.matrixAutoUpdate = false;
      this.frame.add(mesh);
      this.weapon = { model, mesh };
    }
    return this.weapon.mesh;
  }

  /** Drops the agent and weapon; their shared resources stay with `PlayerFigures`. */
  undress(): void {
    if (this.agent !== null) { this.frame.remove(this.agent.mesh); this.agent.mesh.skeleton.dispose(); this.agent = null; }
    this.hold(null, null);
  }
}

export class PlayerFigures {
  /** Sun and tone curve: copied from the map, shared by every player material. */
  readonly uniforms: Uniforms = {
    toneCurve: { value: new Vector4() },
    toneRange: { value: new Vector4() },
    sunDirection: { value: new Vector3() },
    sunColor: { value: new Vector3() },
    playerAmbient: { value: AMBIENT },
    playerEnvironment: { value: ENVIRONMENT },
  };
  private models: PlayerModels | null = null;
  private rig: PoseRig | null = null;
  private buffers: PoseBuffers | null = null;
  private motion: { readonly frames: readonly ReplayFrameRecord[]; readonly table: PlayerMotion } | null = null;
  /** Null for a model this GPU cannot sample the textures of. */
  private readonly resources = new Map<SkinnedModel, ModelResources | null>();
  private readonly figures = new Set<PlayerFigure>();

  constructor(private readonly supports: (extension: string) => boolean) {
    this.setLighting(null);
  }

  setLighting(lighting: MapLighting | null): void {
    const curve = lighting === null ? null : tonemapCurve(lighting.tonemap);
    (this.uniforms['toneCurve']!.value as Vector4).set(...(curve === null ? [0, 1, 0, 0] as const : [curve.p, curve.q, curve.r, curve.s] as const));
    (this.uniforms['toneRange']!.value as Vector4).set(...(curve === null ? [1, 1, 1e6, 1] as const : [curve.u, curve.scale, curve.white, curve.gain] as const));
    const direction = lighting?.sunDirection ?? DEFAULT_SUN_DIRECTION;
    (this.uniforms['sunDirection']!.value as Vector3).set(...sourcePoint(direction)).normalize();
    (this.uniforms['sunColor']!.value as Vector3).set(...(lighting?.sunColor ?? DEFAULT_SUN_COLOR));
  }

  /** Null while assets load or when they are unavailable: then no figure is drawn. */
  setModels(models: PlayerModels | null): void {
    if (models?.kit !== this.models?.kit) {
      this.rig = models === null ? null : createPoseRig(models.kit);
      this.buffers = this.rig === null ? null : new PoseBuffers(this.rig);
      this.motion = null;
      for (const figure of this.figures) figure.undress();
    }
    this.models = models;
    const kept = new Set<SkinnedModel>();
    for (const model of [...models?.agents.values() ?? [], ...models?.weapons.values() ?? []]) if (model !== null) kept.add(model);
    for (const figure of this.figures) {
      if (figure.agent !== null && !kept.has(figure.agent.model)) figure.undress();
      if (figure.weapon !== null && !kept.has(figure.weapon.model)) figure.hold(null, null);
    }
    for (const [model, resources] of this.resources) {
      if (kept.has(model)) continue;
      this.release(resources);
      this.resources.delete(model);
    }
  }

  createFigure(): PlayerFigure {
    const figure = new PlayerFigure();
    this.figures.add(figure);
    return figure;
  }

  /** Poses a player's figure at `tick`; hides it when the player has no drawable model. */
  update(figure: PlayerFigure, player: ReplayPlayerRecord, frames: readonly ReplayFrameRecord[], tickRate: number, tick: number): void {
    const character = playerCharacter(player);
    const agent = character === null ? null : this.models?.agents.get(character) ?? null;
    const agentResources = agent === null ? null : this.upload(agent);
    if (this.rig === null || this.buffers === null || agent === null || agentResources === null) {
      figure.root.visible = false;
      figure.undress();
      return;
    }
    figure.root.visible = true;
    figure.root.rotation.y = (player.yaw * Math.PI) / 180;
    if (this.motion?.frames !== frames) this.motion = { frames, table: playerMotion(this.rig, frames, tickRate) };
    posePlayer(this.buffers, { item: player.weapon_item, duck: player.duck, yaw: player.yaw,
      motion: motionAt(this.motion.table, frames, player.id, tick) });

    const dressed = figure.wear(agent, agentResources, this.rig);
    skinMatrices(this.buffers, dressed.target, dressed.skin);
    dressed.mesh.skeleton.bones.forEach((bone, index) => bone.matrixWorld.fromArray(dressed.skin, index * 16));

    const key = playerWeaponKey(player);
    const weapon = key === null ? null : this.models?.weapons.get(key) ?? null;
    const held = figure.hold(weapon, weapon === null ? null : this.upload(weapon));
    // A weapon model always carries `attach`.
    if (held !== null) held.visible = this.place(held, weapon!.attach!);
  }

  /**
   * The unskinned weapon `item` as a prop in its model's orientation: its origin at the middle of the model's bounds,
   * or at the middle of their underside for `base`. Null when that weapon is not loaded, failed or this GPU cannot draw
   * it. Its resources are shared and released by `setModels`: drop the prop when the models change.
   */
  prop(item: number, anchor: 'centre' | 'base'): Object3D | null {
    const model = this.models?.weapons.get(weaponAssetKey(item, null)) ?? null;
    const resources = model === null ? null : this.upload(model);
    if (resources === null) return null;
    const mesh = new Mesh(resources.geometry, resources.materials as MeshBasicMaterial[]);
    if (resources.geometry.boundingBox === null) resources.geometry.computeBoundingBox();
    const bounds = resources.geometry.boundingBox!;
    bounds.getCenter(mesh.position).negate();
    if (anchor === 'base') mesh.position.z = -bounds.min.z;
    const frame = sourceFrame();
    frame.add(mesh);
    const root = new Group();
    root.add(frame);
    return root;
  }

  private readonly placement = new Float32Array(16);

  private place(mesh: Mesh, attach: readonly number[]): boolean {
    if (!weaponMatrix(this.buffers!, attach, this.placement)) return false;
    mesh.matrix.fromArray(this.placement);
    mesh.matrixWorldNeedsUpdate = true;
    return true;
  }

  dispose(): void {
    for (const figure of this.figures) figure.undress();
    this.figures.clear();
    for (const resources of this.resources.values()) this.release(resources);
    this.resources.clear();
    this.models = null;
    this.rig = null;
    this.buffers = null;
    this.motion = null;
  }

  private release(resources: ModelResources | null): void {
    if (resources === null) return;
    resources.geometry.dispose();
    for (const material of resources.materials) material.dispose();
    for (const texture of resources.textures) texture.dispose();
  }

  /** The model's upload, made on first use; null when this GPU cannot sample one of its textures. */
  private upload(model: SkinnedModel): ModelResources | null {
    const existing = this.resources.get(model);
    if (existing !== undefined) return existing;
    const drawable = model.textures.every(({ encoding }) => {
      const needed = textureExtension(encoding, true);
      return needed === null || this.supports(needed);
    });
    let resources: ModelResources | null = null;
    if (drawable) {
      const geometry = new BufferGeometry()
        .setAttribute('position', new BufferAttribute(model.positions, 3))
        .setAttribute('normal', new BufferAttribute(model.normals, 3))
        .setAttribute('uv', new BufferAttribute(model.uvs, 2))
        .setAttribute('skinIndex', new BufferAttribute(model.joints, 4))
        .setAttribute('skinWeight', new BufferAttribute(model.weights, 4, true))
        .setIndex(new BufferAttribute(model.indices, 1));
      for (const draw of model.draws) geometry.addGroup(draw.first, draw.count, draw.material);
      const textures = model.textures.map((texture) => createTexture(texture, true));
      const materials = model.materials.map((material) => createMaterial(material, material.texture === null ? null : textures[material.texture]!, this.uniforms));
      resources = { geometry, materials, textures };
    }
    this.resources.set(model, resources);
    return resources;
  }
}
