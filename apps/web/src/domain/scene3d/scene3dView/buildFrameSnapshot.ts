import type {
  CameraPoseDiagnostic,
  CameraSample,
  ReplayBulletTrace,
  ReplayFrameRecord,
  ReplayHeDetonation,
} from '../../../shared/desktop/dto';
import { frameIndexAtTick, interpolateDynamicPropState, type TickRange } from '../../map/replayModel';
import type {
  NativeBombState,
  NativeCameraSample,
  NativeCharmState,
  NativeCombatEvent,
  NativeFlashMode,
  NativeGloveState,
  NativeInventoryWeapon,
  NativePaintState,
  NativePlayerState,
  NativePropState,
  NativeSceneFrameSnapshot,
  NativeStickerState,
  NativeUtilityState,
  ReplayShot,
} from '../nativeScene3d';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from '../types';
import { sampleCameraAtTick, SCENE3D_MODES } from './cameraMath';
import { indexedDeaths, indexedFires, indexedHeDetonations, indexedHurts, indexedImpacts, indexedTraces } from './combatEventIndex';
import {
  buildActiveTracers,
  decodeInventoryItemCosmetics,
  sampleServerTime,
  sampleSmokeKeyframes,
} from './replayCosmetics';
import { playerInterpolator } from './playerInterpolation';
import {
  attachRoundDecalHistory,
  latestBombPlantTick,
  queryRoundDecalHistory,
  resolveRoundIndex,
  type BombTransition,
  type BreakableTransition,
  type RoundDecalBucket,
  type RoundDecalCache,
} from './roundEvents';
import { visitTickRange } from './tickRange';

function impactVelocity(
  frames: readonly ReplayFrameRecord[],
  effect: ReplayFrameRecord['projectiles'][number],
  tickRate: number,
): readonly [number, number, number] | null {
  if (effect.owner_id === null) return null;
  for (let i = frameIndexAtTick(frames, effect.start_tick - 1); i >= 0; i--) {
    const frame = frames[i]!;
    const dt = (effect.start_tick - frame.tick) / tickRate;
    if (dt > 0.125) break;
    const flight = frame.projectiles.find((p) =>
      p.phase === 'flying' && p.kind === effect.kind && p.owner_id === effect.owner_id);
    if (flight === undefined) continue;
    const [x, y, z] = effect.position;
    const dx = x - flight.position[0];
    const dy = y - flight.position[1];
    const dz = z - flight.position[2];
    return Math.hypot(dx, dy, dz) <= 1050 * dt + 8 ? [dx / dt, dy / dt, dz / dt] : null;
  }
  return null;
}

// Match stationary cells across sampled frames. Their array index can change
// when flame sites are added or extinguished.
function fireCellsAt(
  frames: readonly ReplayFrameRecord[],
  index: number,
  projectile: ReplayFrameRecord['projectiles'][number],
  tickRate: number,
) {
  const births = new Map<string, number>();
  const start = Math.max(0, frameIndexAtTick(frames, projectile.start_tick));
  for (let i = start; i <= index; i++) {
    const frame = frames[i]!;
    const live = frame.projectiles.find((p) => p.id === projectile.id);
    if (live === undefined) continue;
    const positions = new Set(live.flames.map((pos) => pos.join(',')));
    for (const key of births.keys()) {
      if (!positions.has(key)) births.delete(key);
    }
    for (const key of positions) {
      if (!births.has(key)) births.set(key, frame.tick);
    }
  }
  return projectile.flames.map((position) => ({
    position,
    birthSec: Math.max(0, births.get(position.join(','))! - projectile.start_tick) / tickRate,
  }));
}

const DEFAULT_FLASH_MODE: NativeFlashMode = 'observer';
const C4_TIMER_SECONDS = 40;
const DEFUSE_KIT_ITEM = 55;
export interface BuildFrameSnapshotParams {
  readonly frames: readonly ReplayFrameRecord[];
  readonly bulletTraces: readonly ReplayBulletTrace[];
  readonly heDetonations: readonly ReplayHeDetonation[];
  readonly dynamicProps: Scene3DState['dynamicProps'];
  readonly replayEvents: PlayerReplayEvents | undefined;
  readonly rounds: readonly TickRange[] | undefined;
  readonly breakableTransitions: readonly BreakableTransition[];
  readonly bombTransitions: readonly BombTransition[];
  readonly roundDecalBuckets: readonly RoundDecalBucket[];
  readonly roundDecalCache: RoundDecalCache;
  readonly seekRevision?: number;
  readonly cameraSamples: readonly CameraSample[] | null;
  readonly cameraDiagnostics: readonly CameraPoseDiagnostic[] | null;
  readonly cameraPath: readonly NativeCameraSample[];
  readonly cameraAspectRatio: number | null;
  readonly shot?: ReplayShot | undefined;
  readonly tick: number;
  readonly tickRate: number;
  readonly mode: Scene3DMode;
  readonly selectedPlayerId: string | null;
  readonly showPlayers: boolean;
  readonly showUtilities: boolean;
  readonly showBomb: boolean;
  readonly cutaway: boolean;
}

export function buildFrameSnapshot({
  frames,
  bulletTraces,
  heDetonations,
  dynamicProps,
  replayEvents,
  rounds,
  breakableTransitions,
  bombTransitions,
  roundDecalBuckets,
  roundDecalCache,
  seekRevision = 0,
  cameraSamples,
  cameraDiagnostics,
  cameraPath,
  cameraAspectRatio,
  shot,
  tick,
  tickRate,
  mode,
  selectedPlayerId,
  showPlayers,
  showUtilities,
  showBomb,
  cutaway,
}: BuildFrameSnapshotParams): NativeSceneFrameSnapshot {
  const players: NativePlayerState[] = [];
  const utilities: NativeUtilityState[] = [];
  const events: NativeCombatEvent[] = [];
  let bomb: NativeBombState | null = null;
  const safeTickRate = Math.max(1, tickRate);
  const cameraPose = sampleCameraAtTick(cameraSamples, cameraDiagnostics, tick);
  const roundIndex = resolveRoundIndex(rounds, tick);
  const roundStart = rounds?.[roundIndex]?.startTick ?? -Infinity;
  const eventStart = Math.max(roundStart, tick - safeTickRate * 0.25);
  const firingPlayers = new Set<string>();
  visitTickRange(indexedFires(frames), eventStart, tick, (fire) => {
    firingPlayers.add(fire.playerId);
    events.push(fire);
  });

  if (frames.length > 0) {
    const idx = Math.max(0, frameIndexAtTick(frames, tick));
    const frameA = frames[idx]!;
    const frameB = frames[Math.min(frames.length - 1, idx + 1)]!;
    const span = frameB.tick - frameA.tick;
    const alpha = span > 0 ? Math.max(0, Math.min(1, (tick - frameA.tick) / span)) : 0;
    const dtSec = span > 0 ? span / safeTickRate : 0;
    const interpolatePlayer = playerInterpolator(
      frames, idx, rounds, safeTickRate, tick, alpha, shot,
    );
    const nextPlayersById = new Map(frameB.players.map((p) => [p.id, p]));
    const playerTeams = new Map<string, string>();

    for (const p of frameA.players) {
      const next = nextPlayersById.get(p.id);
      const team = p.side === 'CT' || p.side === 'T' ? p.side : '';
      playerTeams.set(p.id, team);

      const motion = p.motion;
      const switched = next?.motion?.weapon_switch_tick;
      const continuous = next?.alive && p.alive && next.motion?.pawn_entity === motion?.pawn_entity
        && dtSec > 0 && dtSec <= 0.25 && resolveRoundIndex(rounds, frameB.tick) === roundIndex;
      const equipment = continuous && switched != null && switched > frameA.tick && switched <= tick ? next : p;
      const weaponMotion = equipment.motion;
      const upcoming = next?.motion?.weapon_inspect;
      const inspect = continuous && upcoming && upcoming[0] > frameA.tick && upcoming[0] <= tick
        && next.motion?.active_weapon_entity === weaponMotion?.active_weapon_entity
        ? upcoming : weaponMotion?.weapon_inspect;
      const inv = equipment.inventory;
      const hasDefuser = team === 'CT' && inv?.weapons.some(({ item }) => item === DEFUSE_KIT_ITEM) === true;
      let glove: NativeGloveState | null = null;
      if (inv?.glove !== null && inv?.glove !== undefined) {
        const dec = decodeInventoryItemCosmetics(inv.glove);
        glove = { itemDef: inv.glove.item, paint: dec.paint };
      }
      const inventoryWeapons: NativeInventoryWeapon[] = [];
      let activeStickers: readonly NativeStickerState[] = [];
      let activeStattrak: number | null = null;
      let activeNametag: string | null = null;
      let activeCharm: NativeCharmState | null = null;
      let activePaint: NativePaintState | null =
        equipment.weapon_paint !== null
          ? { kit: equipment.weapon_paint.kit, seed: equipment.weapon_paint.seed, wear: equipment.weapon_paint.wear }
          : null;
      if (inv !== undefined) {
        for (const item of inv.weapons) {
          if (item.item === DEFUSE_KIT_ITEM) continue;
          const dec = decodeInventoryItemCosmetics(item);
          inventoryWeapons.push({
            itemDef: item.item,
            active: item.active,
            paint: dec.paint,
            stickers: dec.stickers,
            stattrak: dec.stattrak,
            nametag: item.name,
            charm: dec.charm,
          });
          if (item.active || (equipment.weapon_item !== null && item.item === equipment.weapon_item)) {
            if (activePaint === null && dec.paint !== null) activePaint = dec.paint;
            if (activeStickers.length === 0 && dec.stickers.length > 0) activeStickers = dec.stickers;
            if (activeStattrak === null && dec.stattrak !== null) activeStattrak = dec.stattrak;
            if (activeNametag === null && item.name !== null) activeNametag = item.name;
            if (activeCharm === null && dec.charm !== null) activeCharm = dec.charm;
          }
        }
      }
      // A flash can start between world samples. Only its dated clock can
      // come from the next packet, and only on the same live pawn.
      const nextFlash = next?.motion?.flash_onset_tick;
      const started = continuous && nextFlash != null && nextFlash > frameA.tick && nextFlash <= tick;
      const flash = started ? next.motion : motion;
      const sample = started ? frameB.tick : frameA.tick;
      const packet = Math.max(frameA.tick, Math.floor(tick));
      const flashRemaining = Math.max(0, (flash?.flash_remaining ?? 0) - (packet - sample) / safeTickRate);
      const flashMaxAlpha = flash?.flash_max_alpha ?? 0;
      const flashOnsetTick = flashRemaining > 0 ? flash?.flash_onset_tick ?? null : null;
      const flashDuration =
        flashOnsetTick !== null
          ? Math.max(0, flashRemaining + (packet - flashOnsetTick) / safeTickRate)
          : 0;

      players.push({
        id: p.id,
        team,
        alive: p.alive,
        ...interpolatePlayer(p, next),
        health: p.health,
        weapon: equipment.weapon || null,
        hasC4: frameA.bomb?.carrier_id === p.id,
        hasDefuser,
        onLadder: motion?.on_ladder ?? false,
        zoomLevel: weaponMotion?.zoom_level ?? (weaponMotion?.scoped === true ? 1 : 0),
        flashAlpha: flashMaxAlpha,
        flashMaxAlpha,
        flashDuration,
        flashRemaining,
        flashOnsetTick,
        leftHanded: motion?.left_handed ?? false,
        viewmodelFov: motion?.viewmodel_fov ?? null,
        viewmodelOffset: motion?.viewmodel_offset ?? null,
        weaponSwitchTick: weaponMotion?.weapon_switch_tick ?? null,
        weaponDrawAlt: weaponMotion?.weapon_draw_alt ?? false,
        weaponInspect: inspect && inspect[0] <= tick ? inspect : null,
        reloading: weaponMotion?.reloading ?? false,
        firing: firingPlayers.has(p.id),
        activeWeaponAmmo: weaponMotion?.active_weapon_ammo ?? null,
        activeWeaponEntity: weaponMotion?.active_weapon_entity ?? null,
        silencerOn: weaponMotion?.silencer_on ?? null,
        throwStrength: weaponMotion?.throw_strength ?? null,
        needsBoltAction: weaponMotion?.needs_bolt_action ?? false,
        secondaryFire: p.input?.secondary_fire ?? false,
        pinPulled: weaponMotion?.pin_pulled ?? false,
        planting: motion?.planting ?? false,
        defusing: motion?.defusing ?? false,
        characterDef: p.character,
        meshGroupMask: inv?.mesh_group_mask ?? null,
        glove,
        weaponItemDef: equipment.weapon_item,
        weaponPaint: activePaint,
        weaponStickers: activeStickers,
        weaponStattrak: activeStattrak,
        weaponNametag: activeNametag,
        weaponCharm: activeCharm,
        inventory: inventoryWeapons,
      });
    }

    const nextProjById = new Map(frameB.projectiles.map((pr) => [pr.id, pr]));
    for (const proj of frameA.projectiles) {
      if (!proj.active) continue;
      const flying = proj.phase === 'flying';
      const remaining = Math.max(0, proj.end_tick - tick) / safeTickRate;
      const ageSec = Math.max(0, tick - proj.start_tick) / safeTickRate;
      const durationSec = proj.end_tick > proj.start_tick ? (proj.end_tick - proj.start_tick) / safeTickRate : null;
      const fadeAlpha = flying ? 1 : Math.min(1, Math.max(0.15, remaining / 1.2));
      const kindLower = proj.kind.toLowerCase();
      const ownerTeam = proj.owner_id !== null ? (playerTeams.get(proj.owner_id) ?? null) : null;
      const nextProj = nextProjById.get(proj.id);
      const interpProj = flying && nextProj !== undefined && alpha > 0;
      const projPosition: readonly [number, number, number] = interpProj
        ? [
          proj.position[0] + (nextProj.position[0] - proj.position[0]) * alpha,
          proj.position[1] + (nextProj.position[1] - proj.position[1]) * alpha,
          proj.position[2] + (nextProj.position[2] - proj.position[2]) * alpha,
        ]
        : [proj.position[0], proj.position[1], proj.position[2]];
      const projVelocity: readonly [number, number, number] | null =
        flying && nextProj !== undefined && dtSec > 1e-4
          ? [
            (nextProj.position[0] - proj.position[0]) / dtSec,
            (nextProj.position[1] - proj.position[1]) / dtSec,
            (nextProj.position[2] - proj.position[2]) / dtSec,
          ]
          : null;

      if (proj.flames.length > 0) {
        utilities.push({
          id: proj.id,
          team: ownerTeam,
          kind: kindLower.includes('incendiary') ? 'incendiary' : 'molotov',
          position: [proj.position[0], proj.position[1], proj.position[2]],
          radius: proj.radius ?? 120,
          alpha: fadeAlpha,
          flying: false,
          ageSec,
          durationSec,
          fireCells: fireCellsAt(frames, idx, proj, safeTickRate),
          velocity: ageSec < 1.5 && kindLower.includes('incendiary') ? impactVelocity(frames, proj, safeTickRate) : null,
        });
      } else {
        const smoke = sampleSmokeKeyframes(proj.smoke_field, tick, safeTickRate);
        const smokeColor: readonly [number, number, number] | null =
          proj.smoke_color !== undefined
            ? [
              proj.smoke_color[0] / 255,
              proj.smoke_color[1] / 255,
              proj.smoke_color[2] / 255,
            ]
            : null;
        utilities.push({
          id: proj.id,
          team: ownerTeam,
          kind: kindLower,
          position: projPosition,
          radius: proj.radius ?? (kindLower === 'smoke' ? 144 : 72),
          alpha: fadeAlpha,
          flying,
          ageSec,
          durationSec,
          smokeField: smoke.smokeField,
          prevSmokeField: smoke.prevSmokeField,
          smokeFieldMix: smoke.smokeFieldMix,
          smokeClockSec: smoke.smokeClockSec,
          smokeColor,
          velocity: projVelocity,
        });
      }
    }

    if (frameA.bomb !== null) {
      const plantedAtTick = latestBombPlantTick(bombTransitions, rounds, tick);
      const nextBomb = frameB.bomb;
      const interpBomb = nextBomb !== null && nextBomb.state === frameA.bomb.state && alpha > 0;
      const bombPos: readonly [number, number, number] = interpBomb
        ? [
          frameA.bomb.position[0] + (nextBomb.position[0] - frameA.bomb.position[0]) * alpha,
          frameA.bomb.position[1] + (nextBomb.position[1] - frameA.bomb.position[1]) * alpha,
          frameA.bomb.position[2] + (nextBomb.position[2] - frameA.bomb.position[2]) * alpha,
        ]
        : [frameA.bomb.position[0], frameA.bomb.position[1], frameA.bomb.position[2]];
      bomb = {
        position: bombPos,
        phase: frameA.bomb.state,
        plantedAtTick,
        explodeAtTick: plantedAtTick !== null ? plantedAtTick + C4_TIMER_SECONDS * safeTickRate : null,
        holderId: frameA.bomb.carrier_id,
      };
    }
  }

  const heWindow = safeTickRate * 0.45;
  visitTickRange(indexedHeDetonations(heDetonations), tick - heWindow, tick, (he) => {
    const dt = tick - he.tick;
    const progress = dt / heWindow;
    utilities.push({
      kind: 'hegrenade',
      position: he.position,
      radius: 35 + progress * 140,
      alpha: 1 - progress,
      flying: false,
      ageSec: dt / safeTickRate,
    });
    if (he.tick >= eventStart) events.push(he);
  });

  const tracers = buildActiveTracers(indexedTraces(frames, bulletTraces), tick, safeTickRate);
  visitTickRange(indexedImpacts(bulletTraces), eventStart, tick, (impact) => events.push(impact));
  // Match the maximum authored lifetime of the POV damage layer in the native renderer.
  visitTickRange(indexedHurts(frames, replayEvents?.hurtEvents), Math.max(roundStart, tick - safeTickRate * 1.125), tick, (hurt) => events.push(hurt));
  if (roundIndex >= 0) {
    visitTickRange(indexedDeaths(replayEvents?.deathEvents), roundStart, tick, (death) => events.push(death));
  }

  visitTickRange(breakableTransitions, eventStart, tick, ({ tick, entityIndex, position }) => {
    events.push({ kind: 'breakable', tick, entityIndex, position });
  });
  visitTickRange(bombTransitions, eventStart, tick, ({ tick, event, position }) => {
    events.push({ kind: 'bomb', tick, event, position });
  });

  const roundDecals = queryRoundDecalHistory(roundDecalBuckets, roundIndex, tick, roundDecalCache, seekRevision);

  const propStates: NativePropState[] = [];
  if (dynamicProps !== undefined) {
    for (const prop of dynamicProps) {
      const state = interpolateDynamicPropState(prop, tick);
      propStates.push({
        entityIndex: prop.id,
        kind: prop.kind,
        spawnOrigin: prop.spawn_origin,
        name: prop.name,
        visible: state.intact,
        angles: state.angles,
      });
    }
  }

  return attachRoundDecalHistory({
    tick,
    tickRate,
    serverTimeSec: sampleServerTime(frames, tick, safeTickRate),
    roundNumber: rounds?.length && roundIndex >= 0 ? roundIndex + 1 : null,
    flashMode: DEFAULT_FLASH_MODE,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway: mode === SCENE3D_MODES.camera ? false : cutaway,
    cameraAspectRatio,
    shot: shot ?? null,
    cameraPose,
    cameraPath: mode === SCENE3D_MODES.camera ? [] : cameraPath,
    players,
    utilities,
    tracers,
    bomb,
    dynamicProps: propStates,
    events,
    roundDecalRevision: roundDecals.revision,
  }, roundDecals);
}
