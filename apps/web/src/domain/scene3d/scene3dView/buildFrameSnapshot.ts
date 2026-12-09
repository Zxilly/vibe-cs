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
  NativeTracerState,
  NativeUtilityState,
} from '../nativeScene3d';
import type { PlayerReplayEvents, Scene3DMode, Scene3DState } from '../types';
import { centeredVelocity, lerpAngleDeg, sampleCameraAtTick, SCENE3D_MODES } from './cameraMath';
import { droppedWeaponsAtTick, type RoundDropSchedule } from './droppedWeapons';
import {
  buildActiveTracers,
  decodeInventoryItemCosmetics,
  isDeathEvent,
  isHurtEvent,
  sampleSmokeKeyframes,
} from './replayCosmetics';
import {
  latestBombPlantTick,
  queryRoundDecalHistory,
  resolveRoundNumber,
  type BombTransition,
  type BreakableTransition,
  type RoundDecalBucket,
  type RoundDecalCache,
} from './roundEvents';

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
  readonly droppedWeaponSchedules: readonly RoundDropSchedule[];
  readonly breakableTransitions: readonly BreakableTransition[];
  readonly bombTransitions: readonly BombTransition[];
  readonly roundDecalBuckets: readonly RoundDecalBucket[];
  readonly roundDecalCache: RoundDecalCache;
  readonly cameraSamples: readonly CameraSample[] | null;
  readonly cameraDiagnostics: readonly CameraPoseDiagnostic[] | null;
  readonly cameraPath: readonly NativeCameraSample[];
  readonly cameraAspectRatio: number | null;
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
  droppedWeaponSchedules,
  breakableTransitions,
  bombTransitions,
  roundDecalBuckets,
  roundDecalCache,
  cameraSamples,
  cameraDiagnostics,
  cameraPath,
  cameraAspectRatio,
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
  const eventWindowTicks = safeTickRate * 0.25;

  if (frames.length > 0) {
    const idx = Math.max(0, frameIndexAtTick(frames, tick));
    const framePrev = idx > 0 ? frames[idx - 1]! : null;
    const frameA = frames[idx]!;
    const frameB = frames[Math.min(frames.length - 1, idx + 1)]!;
    const span = frameB.tick - frameA.tick;
    const alpha = span > 0 ? Math.max(0, Math.min(1, (tick - frameA.tick) / span)) : 0;
    const dtSec = span > 0 ? span / safeTickRate : 0;
    const prevPlayersById = framePrev !== null ? new Map(framePrev.players.map((p) => [p.id, p])) : null;
    const nextPlayersById = new Map(frameB.players.map((p) => [p.id, p]));
    const firingPlayers = new Set<string>();
    const playerTeams = new Map<string, string>();

    // Scan `[framePrev, frameA, frameB]` so fires occurring between `frameA.tick` and `frameB.tick`
    // (stored on `frameB.weapon_fires`) emit on their exact demo tick instead of lagging up to 8 ticks.
    const fireFrames = [framePrev, frameA, frameB !== frameA ? frameB : null];
    for (const ff of fireFrames) {
      if (ff?.weapon_fires === undefined) continue;
      for (const wf of ff.weapon_fires) {
        if (tick - wf.tick >= 0 && tick - wf.tick <= eventWindowTicks) {
          firingPlayers.add(wf.player_id);
          events.push({
            kind: 'fire',
            tick: wf.tick,
            playerId: wf.player_id,
            weaponItemDef: wf.weapon_item,
            silenced: wf.silenced,
          });
        }
      }
    }

    for (const p of frameA.players) {
      const next = nextPlayersById.get(p.id);
      const interp = next !== undefined && next.alive === p.alive && alpha > 0;
      const team = p.side === 'CT' || p.side === 'T' ? p.side : '';
      playerTeams.set(p.id, team);

      // Centered two-segment velocity avoids piecewise jumps every 8 ticks.
      const prev = prevPlayersById?.get(p.id);
      const prevDt = framePrev !== null ? (frameA.tick - framePrev.tick) / safeTickRate : 0;
      const velocity = centeredVelocity(
        p.position,
        prev !== undefined && prev.alive === p.alive ? prev.position : null,
        next !== undefined && next.alive === p.alive ? next.position : null,
        prevDt,
        dtSec,
      );

      const motion = p.motion;
      const inv = p.inventory;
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
        p.weapon_paint !== null
          ? { kit: p.weapon_paint.kit, seed: p.weapon_paint.seed, wear: p.weapon_paint.wear }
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
          if (item.active || (p.weapon_item !== null && item.item === p.weapon_item)) {
            if (activePaint === null && dec.paint !== null) activePaint = dec.paint;
            if (activeStickers.length === 0 && dec.stickers.length > 0) activeStickers = dec.stickers;
            if (activeStattrak === null && dec.stattrak !== null) activeStattrak = dec.stattrak;
            if (activeNametag === null && item.name !== null) activeNametag = item.name;
            if (activeCharm === null && dec.charm !== null) activeCharm = dec.charm;
          }
        }
      }
      const flashRemaining = motion?.flash_remaining ?? 0;
      const flashMaxAlpha = motion?.flash_max_alpha ?? 0;
      const flashOnsetTick = motion?.flash_onset_tick ?? null;
      const flashDuration =
        flashOnsetTick !== null
          ? Math.max(0, flashRemaining + (tick - flashOnsetTick) / safeTickRate)
          : 0;
      const nextFlashOnset = next?.motion?.flash_onset_tick ?? null;
      const flashCaptureOnsetTick =
        nextFlashOnset !== null && nextFlashOnset > tick ? nextFlashOnset : null;

      players.push({
        id: p.id,
        team,
        alive: p.alive,
        position: interp
          ? [
            p.position[0] + (next.position[0] - p.position[0]) * alpha,
            p.position[1] + (next.position[1] - p.position[1]) * alpha,
            p.position[2] + (next.position[2] - p.position[2]) * alpha,
          ]
          : [p.position[0], p.position[1], p.position[2]],
        yaw: interp ? lerpAngleDeg(p.yaw, next.yaw, alpha) : p.yaw,
        pitch: interp ? p.pitch + (next.pitch - p.pitch) * alpha : p.pitch,
        duck: interp ? p.duck + (next.duck - p.duck) * alpha : p.duck,
        health: p.health,
        weapon: p.weapon || null,
        hasC4: frameA.bomb?.carrier_id === p.id,
        hasDefuser,
        velocity,
        onGround: motion?.airborne !== true,
        onLadder: motion?.on_ladder ?? false,
        eyeOffsetZ: motion?.eye_offset_z ?? null,
        aimPunch: motion !== undefined ? [motion.aim_punch_pitch, motion.aim_punch_yaw] : [0, 0],
        viewPunch: motion?.view_punch ?? [0, 0, 0],
        zoomLevel: motion?.zoom_level ?? (motion?.scoped === true ? 1 : 0),
        flashAlpha: flashMaxAlpha,
        flashMaxAlpha,
        flashDuration,
        flashRemaining,
        flashOnsetTick,
        flashCaptureOnsetTick,
        leftHanded: motion?.left_handed ?? false,
        viewmodelFov: motion?.viewmodel_fov ?? null,
        reloading: motion?.reloading ?? false,
        firing: firingPlayers.has(p.id),
        activeWeaponAmmo: motion?.active_weapon_ammo ?? null,
        activeWeaponEntity: motion?.active_weapon_entity ?? null,
        silencerOn: motion?.silencer_on ?? null,
        throwStrength: motion?.throw_strength ?? null,
        needsBoltAction: motion?.needs_bolt_action ?? false,
        secondaryFire: p.input?.secondary_fire ?? false,
        pinPulled: motion?.pin_pulled ?? false,
        planting: motion?.planting ?? false,
        defusing: motion?.defusing ?? false,
        characterDef: p.character,
        meshGroupMask: inv?.mesh_group_mask ?? null,
        glove,
        weaponItemDef: p.weapon_item,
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
          fireCells: proj.flames,
        });
      } else {
        const smoke = sampleSmokeKeyframes(proj.smoke_field, tick, safeTickRate);
        const smokeColor: readonly [number, number, number] | null =
          proj.smoke_color !== undefined
            ? [
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[0])) / 255, 2.2),
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[1])) / 255, 2.2),
              Math.pow(Math.max(0, Math.min(255, proj.smoke_color[2])) / 255, 2.2),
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
  for (const he of heDetonations) {
    const dt = tick - he.tick;
    if (dt >= 0 && dt <= heWindow) {
      const progress = dt / heWindow;
      utilities.push({
        kind: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
        radius: 35 + progress * 140,
        alpha: 1 - progress,
        flying: false,
        ageSec: dt / safeTickRate,
      });
    }
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'grenadeDetonate',
        tick: he.tick,
        grenade: 'hegrenade',
        position: [he.position[0], he.position[1], he.position[2]],
      });
    }
  }

  const tracers: NativeTracerState[] = buildActiveTracers(frames, bulletTraces, tick, safeTickRate);
  for (const tr of bulletTraces) {
    const dt = tick - tr.tick;
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'impact',
        tick: tr.tick,
        start: [tr.start[0], tr.start[1], tr.start[2]],
        end: [tr.end[0], tr.end[1], tr.end[2]],
      });
    }
  }

  if (replayEvents?.hurtEvents !== undefined) {
    for (const raw of replayEvents.hurtEvents) {
      if (!isHurtEvent(raw)) continue;
      const dt = tick - raw.tick;
      if (dt >= 0 && dt <= eventWindowTicks) {
        events.push({
          kind: 'hurt',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          damage: raw.damage,
          hitgroup: raw.hitgroup,
          headshot: raw.headshot,
          armorDamage: raw.armor_damage,
        });
      }
    }
  }

  if (replayEvents?.deathEvents !== undefined) {
    for (const raw of replayEvents.deathEvents) {
      if (!isDeathEvent(raw)) continue;
      const dt = tick - raw.tick;
      if (dt >= 0 && dt <= eventWindowTicks) {
        const rag = raw.ragdoll ?? null;
        events.push({
          kind: 'kill',
          tick: raw.tick,
          victimId: raw.victim_player_id,
          attackerId: raw.attacker_player_id,
          headshot: raw.headshot,
          hitgroup: raw.hitgroup,
          victimPosition: rag?.victim_position ?? null,
          attackerPosition: rag?.attacker_position ?? null,
          ragdollVelocity: rag?.ragdoll_velocity ?? null,
          ragdollForce: rag?.ragdoll_force ?? null,
          forceIsDirection: rag?.force_is_direction ?? false,
          deathYaw: rag?.death_yaw ?? null,
        });
      }
    }
  }

  for (const bt of breakableTransitions) {
    const dt = tick - bt.tick;
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'breakable',
        tick: bt.tick,
        entityIndex: bt.entityIndex,
        position: bt.position,
      });
    }
  }

  for (const bombEv of bombTransitions) {
    const dt = tick - bombEv.tick;
    if (dt >= 0 && dt <= eventWindowTicks) {
      events.push({
        kind: 'bomb',
        tick: bombEv.tick,
        event: bombEv.event,
        position: bombEv.position,
      });
    }
  }

  const droppedWeapons = droppedWeaponsAtTick(droppedWeaponSchedules, rounds, tick);
  const roundDecals = queryRoundDecalHistory(roundDecalBuckets, rounds, tick, roundDecalCache);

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

  return {
    tick,
    tickRate,
    roundNumber: resolveRoundNumber(rounds, tick),
    flashMode: DEFAULT_FLASH_MODE,
    mode,
    selectedPlayerId,
    showPlayers,
    showUtilities,
    showBomb,
    cutaway: mode === SCENE3D_MODES.camera ? false : cutaway,
    cameraAspectRatio,
    cameraPose: sampleCameraAtTick(cameraSamples, cameraDiagnostics, tick),
    cameraPath: mode === SCENE3D_MODES.camera ? [] : cameraPath,
    players,
    utilities,
    tracers,
    bomb,
    dynamicProps: propStates,
    droppedWeapons,
    events,
    roundDecalEvents: roundDecals.events,
    roundDecalRevision: roundDecals.revision,
  };
}
