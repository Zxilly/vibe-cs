import {
  BufferAttribute, BufferGeometry, CapsuleGeometry, Group, Line, Mesh,
  type PerspectiveCamera, Raycaster, type Scene, TorusGeometry, type Vector2,
} from 'three';
import { LineBasicNodeMaterial, MeshBasicNodeMaterial } from 'three/webgpu';

import type { MapLightProbe, MapScene } from '../../data/mapSceneBinary';
import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import type { DynamicPointLightUniforms } from './combatEffects';
import type { MapSceneObjects } from './mapSceneObjects';
import { PlayerFigures, type PlayerFigure, type PlayerModels } from './playerFigures';
import { setPlayerAtmosphere, setPlayerBakedLocalLights } from './playerMaterials';
import type { PlayerSunShadowCaster, PlayerSunShadowMesh } from './playerSunShadows';
import { solvePovEyeHeight } from './povOptics';
import { PLAYER_HULL_CONFIG, playerHullHeight } from './scene3dConstants';
import { playerDirection, sourcePoint } from './sceneMath';
import type { Scene3DThemeColors } from './SceneViewportHost';
import type { Scene3DState } from './types';

interface Actor {
  readonly group: Group;
  /** Never drawn: what a click on the player hits. */
  readonly proxy: Mesh<CapsuleGeometry, MeshBasicNodeMaterial>;
  readonly figure: PlayerFigure;
  readonly heading: Line<BufferGeometry, LineBasicNodeMaterial>;
  readonly ring: Mesh<TorusGeometry, MeshBasicNodeMaterial>;
  readonly shadow: PlayerSunShadowCaster & { meshes: PlayerSunShadowMesh[] };
  selectable: boolean;
}

/** Owns player actors, hit proxies, team rings, heading indicators, PlayerFigures, and sun/local shadow caster tracking. */
export class SceneActorStage {
  readonly figures: PlayerFigures;
  models: PlayerModels | null = null;

  private readonly actors = new Map<string, Actor>();
  private readonly bodyA = new MeshBasicNodeMaterial();
  private readonly bodyB = new MeshBasicNodeMaterial();
  private readonly selectedA = new MeshBasicNodeMaterial();
  private readonly selectedB = new MeshBasicNodeMaterial();
  private readonly marker = new MeshBasicNodeMaterial();
  private readonly headingMaterial = new LineBasicNodeMaterial({
    transparent: true,
    opacity: PLAYER_HULL_CONFIG.headingOpacity,
  });
  private readonly capsule = new CapsuleGeometry(
    PLAYER_HULL_CONFIG.bodyRadius,
    PLAYER_HULL_CONFIG.standingHeight - PLAYER_HULL_CONFIG.bodyRadius * 2,
    PLAYER_HULL_CONFIG.capsuleCapSegments,
    PLAYER_HULL_CONFIG.capsuleRadialSegments,
  );
  private readonly ringGeometry = new TorusGeometry(
    PLAYER_HULL_CONFIG.ring.radius,
    PLAYER_HULL_CONFIG.ring.tube,
    PLAYER_HULL_CONFIG.ring.radialSegments,
    PLAYER_HULL_CONFIG.ring.tubularSegments,
  );
  private readonly selectedRingGeometry = new TorusGeometry(
    PLAYER_HULL_CONFIG.selectedRing.radius,
    PLAYER_HULL_CONFIG.selectedRing.tube,
    PLAYER_HULL_CONFIG.selectedRing.radialSegments,
    PLAYER_HULL_CONFIG.selectedRing.tubularSegments,
  );
  private readonly raycaster = new Raycaster();
  private shadowMeshesChanged = false;

  constructor(
    private readonly scene: Scene,
    supportsCapability: (extension: string) => boolean,
    dynamicPointLights: DynamicPointLightUniforms,
  ) {
    this.figures = new PlayerFigures(supportsCapability, dynamicPointLights);
  }

  applyTheme(theme: Scene3DThemeColors): void {
    this.bodyA.color.copy(theme.teamA);
    this.bodyB.color.copy(theme.teamB);
    this.selectedA.color.copy(this.bodyA.color).lerp(theme.onMedia, PLAYER_HULL_CONFIG.selectedRingLerp);
    this.selectedB.color.copy(this.bodyB.color).lerp(theme.onMedia, PLAYER_HULL_CONFIG.selectedRingLerp);
    this.marker.color.copy(theme.onMedia);
    this.headingMaterial.color.copy(theme.onMedia);
  }

  setModels(models: PlayerModels | null): void {
    this.models = models;
    this.figures.setModels(models);
  }

  setLightProbes(probes: readonly MapLightProbe[] | null): void {
    this.figures.setLightProbeVolume(probes);
  }

  clearPhysicsPaths(): void {
    this.figures.clearPhysicsPaths();
  }

  applyMapBinding(map: MapSceneObjects | null, rawMap: MapScene | null): void {
    this.figures.setSurfaceQuery(map?.surfaceQuery);
    this.figures.setLighting(map === null ? null : rawMap!.lighting, map === null ? null : rawMap!.actorLighting);
    this.figures.setLightProbeVolume(null);
    setPlayerAtmosphere(this.figures.uniforms, map);
    setPlayerBakedLocalLights(this.figures.uniforms, map?.bakedLocalLights ?? null);
  }

  getActorGroup(playerId: string): Group | null {
    return this.actors.get(playerId)?.group ?? null;
  }

  updateActors(state: Scene3DState, frame: ReplayFrameRecord | null, tick: number): void {
    for (const actor of this.actors.values()) {
      actor.group.visible = false;
      actor.shadow.active = false;
      actor.selectable = false;
    }
    if (!state.showPlayers || frame === null || frame.players.length === 0) {
      this.figures.clearDroppedMagazines();
      return;
    }
    for (const player of frame.players) {
      const actor = this.ensureActor(player.id);
      const observed = state.mode === 'camera' && state.cameraSamples === null && player.id === state.selectedPlayerId;
      actor.group.position.fromArray(sourcePoint(player.position));
      const height = playerHullHeight(player.duck);
      actor.proxy.scale.y = height / PLAYER_HULL_CONFIG.standingHeight;
      actor.proxy.position.y = height / 2;
      this.figures.update(actor.figure, player, state.frames, state.tickRate, tick, state.replayEvents);
      actor.group.visible = !observed && (player.alive || actor.figure.root.visible);
      actor.selectable = !observed && player.alive;
      const body = actor.figure.agent?.mesh;
      const weapon = actor.figure.weapon?.mesh;
      if (actor.shadow.meshes[0]?.mesh !== body || actor.shadow.meshes[1]?.mesh !== weapon) {
        actor.shadow.meshes = body === undefined ? [] : weapon === undefined ? [{ mesh: body }] : [{ mesh: body }, { mesh: weapon }];
        this.shadowMeshesChanged = true;
      }
      actor.shadow.active = player.alive && actor.figure.root.visible && body !== undefined;
      const teamB = player.team === 'B';
      const selected = player.id === state.selectedPlayerId;
      // Markers are for finding players; a camera shot shows what footage would.
      actor.ring.visible = actor.heading.visible = player.alive && state.mode !== 'camera';
      if (!actor.heading.visible) continue;
      actor.ring.geometry = selected ? this.selectedRingGeometry : this.ringGeometry;
      actor.ring.material = selected ? (teamB ? this.selectedB : this.selectedA) : (teamB ? this.bodyB : this.bodyA);
      const eye = solvePovEyeHeight(player.duck, player.motion?.eye_offset_z);
      const direction = playerDirection(player.yaw, player.pitch);
      const points = actor.heading.geometry.getAttribute('position') as BufferAttribute;
      points.setXYZ(0, 0, eye, 0);
      points.setXYZ(
        1,
        direction[0] * PLAYER_HULL_CONFIG.headingLength,
        eye + direction[1] * PLAYER_HULL_CONFIG.headingLength,
        direction[2] * PLAYER_HULL_CONFIG.headingLength,
      );
      points.needsUpdate = true;
      actor.heading.geometry.computeBoundingSphere();
    }
  }

  pickActor(ndc: Vector2, camera: PerspectiveCamera): string | null {
    this.raycaster.setFromCamera(ndc, camera);
    // The proxies are invisible, which the ray does not test.
    const proxies: Mesh[] = [];
    for (const actor of this.actors.values()) {
      if (actor.selectable) proxies.push(actor.proxy);
    }
    const hit = this.raycaster.intersectObjects(proxies, false)[0];
    if (hit === undefined) return null;
    const playerId = hit.object.userData[PLAYER_HULL_CONFIG.proxyPlayerIdKey];
    return typeof playerId === 'string' ? playerId : null;
  }

  collectShadowCasters(): PlayerSunShadowCaster[] | null {
    if (!this.shadowMeshesChanged) return null;
    this.shadowMeshesChanged = false;
    return [...this.actors.values()].map((actor) => actor.shadow);
  }

  dispose(): void {
    this.figures.dispose();
    for (const actor of this.actors.values()) {
      actor.heading.geometry.dispose();
      this.scene.remove(actor.group);
    }
    this.actors.clear();
    this.capsule.dispose();
    this.ringGeometry.dispose();
    this.selectedRingGeometry.dispose();
    for (const material of [this.bodyA, this.bodyB, this.selectedA, this.selectedB, this.marker, this.headingMaterial]) {
      material.dispose();
    }
  }

  private ensureActor(id: string): Actor {
    const existing = this.actors.get(id);
    if (existing !== undefined) return existing;
    const group = new Group();
    const proxy = new Mesh(this.capsule, this.marker);
    proxy.visible = false;
    proxy.userData[PLAYER_HULL_CONFIG.proxyPlayerIdKey] = id;
    const figure = this.figures.createFigure();
    const heading = new Line(
      new BufferGeometry().setAttribute('position', new BufferAttribute(new Float32Array(6), 3)),
      this.headingMaterial,
    );
    const ring = new Mesh(this.ringGeometry, this.bodyA);
    ring.rotation.x = Math.PI / 2;
    ring.position.y = PLAYER_HULL_CONFIG.ring.elevationY;
    group.add(proxy, figure.root, heading, ring);
    this.scene.add(group);
    const shadow: PlayerSunShadowCaster & { meshes: PlayerSunShadowMesh[] } = {
      root: group,
      meshes: [],
      radius: PLAYER_HULL_CONFIG.shadowRadius,
      height: PLAYER_HULL_CONFIG.shadowHeight,
      active: false,
    };
    const actor: Actor = { group, proxy, figure, heading, ring, shadow, selectable: false };
    this.actors.set(id, actor);
    this.shadowMeshesChanged = true;
    return actor;
  }
}
