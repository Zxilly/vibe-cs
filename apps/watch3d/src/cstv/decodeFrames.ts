import { DemoReader, EntityMode, TeamNumber, entityIdFromHandle, type Player } from 'cs2parser/browser';
import { SmokeInteractions } from './smokeInteractions.ts';
import { cameraKick } from './cameraKick.ts';
import { WeaponActions } from './weaponActions.ts';
import { HudLoadouts, originalOwner } from './hud.ts';
import { itemDefinition, ItemLooks } from './itemLooks.ts';
import { GRENADE_TRAIL_SAMPLES } from '../types/sandbox.ts';
import type {
  GrenadeType, MatchScore, SandboxBomb, SandboxFrame, SandboxGrenade, SandboxInferno,
  SandboxKillEvent, SandboxObserver, SandboxPlayer, SandboxSmoke, SandboxTracer, TeamSide, Vec3, ViewmodelProfile,
} from '../types/sandbox';

const entities = EntityMode.gameplayWith(['CCSObserverPawn', 'CCSPlayerResource']);
type Reader = DemoReader<typeof entities>;
const types = new Map<string, GrenadeType>([
  ['CSmokeGrenadeProjectile', 'smoke'], ['CHEGrenadeProjectile', 'he'],
  ['CFlashbangProjectile', 'flash'], ['CMolotovProjectile', 'molotov'], ['CDecoyProjectile', 'decoy'],
]);

interface Projectile {
  id: string;
  type: GrenadeType;
  thrower?: number;
  last?: SandboxGrenade;
  end?: number;
  impact?: Vec3;
}

function side(p?: Player | null): TeamSide | undefined {
  if (p?.teamNumber === TeamNumber.CounterTerrorists) return 'CT';
  if (p?.teamNumber === TeamNumber.Terrorists) return 'T';
}

// Source stores an animated entity's origin as a world cell and a local offset.
function origin(name: string, props: Record<string, unknown>): Vec3 {
  const prefix = `${name}.CBodyComponentBaseAnimGraph.m_skeletonInstance.m_vecOrigin.`;
  const axis = (key: string) => Number(props[`${prefix}m_cell${key}`] ?? 0) * 512 - 16384
    + Number(props[`${prefix}m_vec${key}`] ?? 0);
  return { x: axis('X'), y: axis('Y'), z: axis('Z') };
}

function readObserver(parser: Reader, controllers: Player[], players: SandboxPlayer[]): SandboxObserver | null {
  for (const p of controllers) {
    if (p.teamNumber !== TeamNumber.Spectators || p.isHLTV || p.isBot) continue;
    const handle = p.entity?.properties['CCSPlayerController.m_hObserverPawn'];
    const id = entityIdFromHandle(handle ?? -1);
    if (id == null) continue;
    const props = parser.getEntity(id, 'CCSObserverPawn');
    if (!props) continue;
    const mode = props['CCSObserverPawn.CCSObserver_ObserverServices.m_iObserverMode'];
    if (mode !== 2 && mode !== 3 && mode !== 4) continue;
    const target = entityIdFromHandle(props['CCSObserverPawn.CCSObserver_ObserverServices.m_hObserverTarget'] ?? -1);
    const controller = target == null ? undefined : controllers.find(c => c.pawnEntityId === target);
    const targetPlayerId = controller && players.find(player => player.slot === controller.userSlot)?.id;
    const rotation = props['CCSObserverPawn.CBodyComponentBaseAnimGraph.m_skeletonInstance.m_angRotation'];
    const position = props['CCSObserverPawn.CBodyComponentBaseAnimGraph.m_skeletonInstance.m_vecOrigin.m_cellX'] != null
      && props['CCSObserverPawn.CBodyComponentBaseAnimGraph.m_skeletonInstance.m_vecOrigin.m_cellY'] != null
      && props['CCSObserverPawn.CBodyComponentBaseAnimGraph.m_skeletonInstance.m_vecOrigin.m_cellZ'] != null
      ? origin('CCSObserverPawn', props) : undefined;
    if (mode === 4 ? !position : !targetPlayerId) continue;
    return { name: p.name, mode, targetPlayerId, position, pitch: rotation?.[0], yaw: rotation?.[1] };
  }
  return null;
}

function score(parser: Reader, mapName: string | undefined, now: number, bomb: SandboxBomb | null): MatchScore {
  const teams = parser.teams;
  const ct = teams.find(t => t.teamNumber === TeamNumber.CounterTerrorists);
  const t = teams.find(t => t.teamNumber === TeamNumber.Terrorists);
  const rules = parser.gameRules;
  const props = rules?.entity?.properties;
  const result = props?.['CCSGameRulesProxy.CCSGameRules.m_iRoundWinStatus'];
  const over = rules?.phase === 'postgame' || result;
  const roundPhase = !rules || rules.isWarmup ? 'warmup' : rules.phase === 'halftime' ? 'halftime'
    : over ? 'over' : rules.isFreezePeriod ? 'freezetime' : bomb?.state === 'planted' ? 'bomb_planted' : 'live';
  let remaining = rules ? rules.roundStartTime + rules.roundTime - now : 0;
  if (roundPhase === 'bomb_planted') remaining = bomb?.fuseTimeRemainingSec ?? 0;
  if (roundPhase === 'warmup') remaining = (props?.['CCSGameRulesProxy.CCSGameRules.m_fWarmupPeriodEnd'] ?? now) - now;
  if (roundPhase === 'freezetime') remaining = (rules?.roundStartTime ?? now) - now;
  if (roundPhase === 'over' || roundPhase === 'halftime') remaining = 0;
  return {
    ctScore: ct?.score ?? 0, tScore: t?.score ?? 0,
    winner: result === TeamNumber.CounterTerrorists ? 'CT' : result === TeamNumber.Terrorists ? 'T' : undefined,
    ctName: ct?.clanName || 'CT', tName: t?.clanName || 'T', mapName,
    roundPhase, roundNumber: Math.max(1, (rules?.roundsPlayed ?? 0) + (over ? 0 : 1)),
    roundTimeRemainingSec: Math.max(0, remaining),
  };
}

function readBomb(parser: Reader, players: SandboxPlayer[], tick: number, rate: number, now: number): SandboxBomb | null {
  const planted = parser.findEntities('CPlantedC4')[0]?.properties;
  if (planted) {
    const state = planted['CPlantedC4.m_bBombDefused'] ? 'defused'
      : planted['CPlantedC4.m_bHasExploded'] ? 'exploded' : 'planted';
    const fuse = Math.max(0, (planted['CPlantedC4.m_flC4Blow'] ?? now) - now);
    const site = planted['CPlantedC4.m_nBombSite'];
    const defusing = Boolean(planted['CPlantedC4.m_bBeingDefused']);
    return {
      state, position: origin('CPlantedC4', planted), site: site === 0 ? 'A' : site === 1 ? 'B' : undefined,
      plantedAtTick: tick - Math.round(((planted['CPlantedC4.m_flTimerLength'] ?? 40) - fuse) * rate),
      fuseTimeRemainingSec: state === 'planted' ? fuse : 0, isBeingDefused: defusing,
      defuseTimeRemainingSec: defusing ? Math.max(0, (planted['CPlantedC4.m_flDefuseCountDown'] ?? now) - now) : undefined,
    };
  }
  const carrier = players.find(p => p.hasBomb);
  if (carrier) return { state: 'carried', position: carrier.position, carrierId: carrier.id };
  const dropped = parser.findEntities('CC4')[0]?.properties;
  return dropped ? { state: 'dropped', position: origin('CC4', dropped) } : null;
}

export function createFrameReader(emit: (frame: SandboxFrame) => void): Reader {
  const parser = new DemoReader({ entities });
  let map: string | undefined;
  let rate = 64;
  let epoch = 0;
  let serverTick: number | undefined;
  let planter: number | undefined;
  let kills: SandboxKillEvent[] = [];
  let traces: SandboxTracer[] = [];
  const interactions = new SmokeInteractions();
  const weapons = new WeaponActions();
  const profiles = new Map<number, ViewmodelProfile>();
  const loadouts = new HudLoadouts();
  const looks = new ItemLooks();
  const ownership = new Map<number, { high: unknown; low: unknown; id?: string }>();
  let sites: MatchScore['sites'];
  const buttons = new Map<number, number>();
  const flashes = new Map<number, { onset: number; end: number; reported?: number }>();
  const projectiles = new Map<number, Projectile>();
  const retired = new Map<number, Projectile>();
  function setMap(name: string | undefined) {
    if (map !== name) sites = undefined;
    map = name;
  }
  parser.on('header', h => { setMap(h.map_name); });
  parser.on('serverinfo', info => {
    if (info.map_name) setMap(info.map_name);
    if (info.tick_interval) rate = Math.round(1 / info.tick_interval);
  });
  parser.on('broadcastsync', s => {
    setMap(s.map);
    rate = s.tps;
    epoch = Date.now() - 1000 * (s.rtdelay + s.tick / rate);
  });
  parser.on('net_Tick', msg => { serverTick = msg.tick; });
  // cs2parser reconstructs deltas per slot. A missing baseline means unknown
  // input. Preserve bit 35 (inspect) without rounding the uint64 payload.
  parser.on('usercommand', ({ playerSlot, cmd }) => {
    const bits = cmd?.base?.buttons_pb?.buttonstate1;
    if (bits == null) buttons.delete(playerSlot);
    else buttons.set(playerSlot, Number(BigInt(bits) & 0xf_ffff_ffffn));
  });
  parser.on('entitycreated', ([index, , , name, serial]) => {
    const type = types.get(name);
    if (type) projectiles.set(index, { id: `${index}:${serial}`, type });
  });
  // Entity removal can precede its detonation event in the same packet.
  // Keep the last sample for this tick only. Deletion alone is not a hit.
  parser.on('entitydeleted', id => {
    const g = projectiles.get(id);
    if (g?.last && !g.last.detonated) retired.set(id, g);
    projectiles.delete(id);
  });
  const events = parser.gameEvents;
  events.on('grenade_flight_end', e => {
    const g = retired.get(e.entityid) ?? projectiles.get(e.entityid);
    if (g) g.end = parser.currentTick;
  });
  events.on('flashbang_detonate', ({ entityid, x, y, z }) => {
    const g = retired.get(entityid) ?? projectiles.get(entityid);
    if (g?.type === 'flash') g.impact = { x, y, z };
  });
  // The fire is a separate entity. Only join it to a disappearing bottle
  // with the same complete pawn handle (including the spawn serial).
  events.on('inferno_startburn', ({ entityid, x, y, z }) => {
    const owner = parser.getEntity(entityid, 'CInferno')?.['CInferno.m_hOwnerEntity'];
    if (entityIdFromHandle(owner ?? -1) == null) return;
    const matches = [...retired.values()].filter(g => g.type === 'molotov' && g.thrower === owner);
    if (matches.length === 1) matches[0].impact = { x, y, z };
  });
  events.on('round_start', () => {
    kills = []; traces = []; planter = undefined; flashes.clear(); weapons.startRound();
    interactions.clear();
  });
  events.on('hegrenade_detonate', ({ x, y, z }) => interactions.detonate(parser.currentTick, { x, y, z }));
  events.on('bomb_beginplant', e => { planter = e.player?.userSlot; });
  events.on('bomb_abortplant', () => { planter = undefined; });
  events.on('bomb_planted', () => { planter = undefined; });
  events.on('player_blind', e => {
    const onset = parser.currentTick;
    if (e.player) flashes.set(e.player.userSlot, { onset, end: onset + rate * e.blind_duration });
  });
  events.on('weapon_fire', e => {
    if (e.player) weapons.events.set(e.player.userSlot, { kind: 'fire', silenced: e.silenced });
  });
  events.on('weapon_reload', e => {
    if (e.player) weapons.events.set(e.player.userSlot, { kind: 'reload' });
  });
  events.on('inspect_weapon', e => {
    if (e.player) weapons.events.set(e.player.userSlot, { kind: 'inspect' });
  });
  events.on('player_death', e => {
    const victimTeam = side(e.player);
    if (!victimTeam || !e.player) return;
    const tick = parser.currentTick;
    kills.push({ id: `${tick}:${e.userid}`, tick, victimTeam, victimName: e.player.name,
      attackerTeam: side(e.attackerPlayer) ?? victimTeam, attackerName: e.attackerPlayer?.name ?? 'World',
      weapon: e.weapon, headshot: e.headshot });
  });
  function trace(player: Player | null | undefined, end: Vec3) {
    const team = side(player);
    const pos = player?.position;
    if (!team || !pos) return;
    const tick = parser.currentTick;
    const height = player?.pawn?.entity?.properties['CCSPlayerPawn.m_vecViewOffset.m_vecZ'] ?? 64;
    const tracer = { id: `${tick}:${player?.userSlot}:${traces.length}`, tick, team, ttlSec: 0.18,
      start: { ...pos, z: pos.z + height }, end, weapon: player?.inventory?.activeItem?.name };
    traces.push(tracer);
    interactions.shoot(tracer);
  }
  events.on('bullet_impact', ({ player, x, y, z }) => trace(player, { x, y, z }));
  events.on('bullet_damage', e => {
    const id = entityIdFromHandle(e.victim_pawn);
    const pos = id == null ? undefined : parser.getPawn(id)?.position;
    if (pos) trace(e.attackerPlayer, { ...pos, z: pos.z + 40 });
  });

  parser.on('tickend', tick => {
    if (tick < 0) {
      buttons.clear();
      weapons.clear();
      retired.clear();
      return;
    }
    const now = (serverTick ?? tick) / rate;
    const players: SandboxPlayer[] = [];
    const controllers = parser.playerControllers;
    for (const p of controllers) {
      const team = side(p);
      if (!team || p.isHLTV) continue;
      const pawn = p.pawn;
      if (!pawn) continue;
      const props = pawn.entity?.properties;
      const slot = p.userSlot;
      const alive = pawn.isAlive;
      // These camera settings rarely change. Share them across all the
      // snapshots in a batch, but never mutate an earlier snapshot.
      const left = props?.['CCSPlayerPawn.m_bLeftHanded'] ?? false;
      const fov = props?.['CCSPlayerPawn.m_flViewmodelFOV'] ?? 68;
      const x = props?.['CCSPlayerPawn.m_flViewmodelOffsetX'] ?? 2.5;
      const y = props?.['CCSPlayerPawn.m_flViewmodelOffsetY'] ?? 0;
      const z = props?.['CCSPlayerPawn.m_flViewmodelOffsetZ'] ?? -1.5;
      let viewmodel = profiles.get(slot);
      if (!viewmodel || viewmodel.left !== left || viewmodel.fov !== fov ||
          viewmodel.x !== x || viewmodel.y !== y || viewmodel.z !== z) {
        viewmodel = { left, fov, x, y, z };
        profiles.set(slot, viewmodel);
      }
      // Some broadcasts omit player_blind. The network value is a snapshot,
      // held constant for many ticks, then occasionally refreshed mid-flash.
      const reported = props?.['CCSPlayerPawn.m_flFlashDuration'];
      let flash = flashes.get(slot);
      if (!alive || (reported === 0 && flash?.reported)) {
        flashes.delete(slot);
        flash = undefined;
      } else if (reported && reported > 0 && reported !== flash?.reported) {
        const end = tick + reported * rate;
        const onset = flash && Math.abs(flash.end - end) < 1 ? flash.onset : tick;
        flash = { onset, end, reported };
        flashes.set(slot, flash);
      }
      const steamId = p.steamId;
      const id = steamId && steamId !== '0' ? steamId : `slot:${slot}`;
      const inventory = p.inventory;
      const active = inventory?.activeItem;
      const weapon: Record<string, unknown> | undefined = active ? parser.entities[active.entityId]?.properties : undefined;
      const gun = active && /^(CWeapon|CAK47|CDEagle)/.test(active.className);
      const ammo = gun && weapon?.[`${active.className}.m_iClip1`];
      const reserve = gun && weapon?.[`${active.className}.m_pReserveAmmo`];
      const variant = weapon?.[`${active?.className}.m_iWeaponGameplayAnimState`];
      const timestamp = weapon?.[`${active?.className}.m_flWeaponGameplayAnimStateTimestamp`];
      const silencer = weapon?.[`${active?.className}.m_bSilencerOn`];
      const high = weapon?.[`${active?.className}.m_OriginalOwnerXuidHigh`];
      const low = weapon?.[`${active?.className}.m_OriginalOwnerXuidLow`];
      // The finish travels with a dropped gun. Gloves belong to its current holder.
      const appearance = weapon && active ? looks.weapon(weapon, active) : undefined;
      let owner = ownership.get(slot);
      if (!owner || high !== owner.high || low !== owner.low) {
        owner = { high, low, id: originalOwner(high, low) };
        ownership.set(slot, owner);
      }
      const event = weapons.events.get(slot);
      const weaponAction = active && alive ? weapons.update(slot, {
        owner: id, handle: active.handle, tick, rate, serverTick,
        variant: typeof variant === 'number' ? variant : undefined,
        timestamp: typeof timestamp === 'number' ? timestamp : undefined,
        nextAttack: props?.['CCSPlayerPawn.CCSPlayer_WeaponServices.m_flNextAttack'],
        reloading: weapon?.[`${active.className}.m_bInReload`] === true,
      }) : weapons.drop(slot);
      const c4 = inventory?.items.find(item => item.className === 'CC4');
      const arming = c4 && parser.getEntity(c4.entityId, 'CC4')?.['CC4.m_bStartedArming'];
      players.push({
        id, slot, steamId, name: p.name, team,
        position: pawn.position, ...pawn.eyeAngles, health: pawn.health, armor: pawn.armor,
        eyeHeight: props?.['CCSPlayerPawn.m_vecViewOffset.m_vecZ'],
        cameraKick: alive ? cameraKick(props, p.entity?.properties['CCSPlayerController.m_nTickBase'], rate) : undefined,
        fov: props?.['CCSPlayerPawn.CCSPlayer_CameraServices.m_iFOV'] || undefined,
        buttons: buttons.get(slot),
        hasHelmet: pawn.hasHelmet, hasDefuser: pawn.hasDefuser, hasBomb: Boolean(c4), alive,
        activeWeapon: active?.name ?? '', money: p.money, kills: p.kills,
        weaponDefIndex: active?.defindex, weaponAction, viewmodel,
        paintKit: appearance?.paintKit, paintSeed: appearance?.seed, paintWear: appearance?.wear,
        stickers: appearance?.stickers, charm: appearance?.charm, gloves: props && looks.gloves(props),
        characterDefIndex: itemDefinition(p.entity?.properties['CCSPlayerController.m_nPawnCharacterDefIndex']),
        loadout: alive && inventory ? loadouts.read(slot, inventory.items) : undefined,
        weaponOwner: owner.id && owner.id !== steamId ? controllers.find(c => c.steamId === owner.id)?.name : undefined,
        placeName: props?.['CCSPlayerPawn.m_szLastPlaceName'] || undefined,
        roundKills: p.entity?.properties['CCSPlayerController.CCSPlayerController_ActionTrackingServices.m_iNumRoundKills'],
        silenced: typeof silencer === 'boolean' ? silencer : event?.kind === 'fire' ? event.silenced : undefined,
        ammo: typeof ammo === 'number' && ammo >= 0 ? ammo : undefined,
        reserveAmmo: reserve instanceof Int32Array && reserve[0] >= 0 ? reserve[0] : undefined,
        deaths: p.deaths, assists: p.assists, colorIndex: p.color,
        flashDuration: Math.max(0, ((flash?.end ?? 0) - tick) / rate),
        flashOnsetTick: flash && tick < flash.end ? flash.onset : undefined,
        isScoped: pawn.isScoped, isDucking: Boolean(pawn.flags & 2 ||
          props?.['CCSPlayerPawn.CCSPlayer_MovementServices.m_bDucking'] ||
          props?.['CCSPlayerPawn.CCSPlayer_MovementServices.m_bDucked']),
        isPlanting: Boolean(arming || planter === slot), isDefusing: pawn.isDefusing,
        isShooting: weaponAction?.kind === 'fire' && weaponAction.variant !== 200 &&
          weaponAction.variant !== 201 && tick - weaponAction.startTick <= rate * 0.1,
      });
    }

    buttons.clear();
    weapons.events.clear();
    const grenades: SandboxGrenade[] = [];
    const smokes: SandboxSmoke[] = [];
    for (const [index, g] of projectiles) {
      const entity = parser.entities[index];
      if (!entity || !entity.className) {
        projectiles.delete(index);
        continue;
      }
      const name = entity.className;
      const props: Record<string, unknown> = entity.properties ?? {};
      g.thrower = Number(props[`${name}.m_hThrower`] ?? -1);
      const handle = entityIdFromHandle(g.thrower);
      const owner = handle == null ? null : parser.getPawn(handle)?.controller;
      const smoke = parser.getEntity(index, 'CSmokeGrenadeProjectile');
      const begin = smoke?.['CSmokeGrenadeProjectile.m_nSmokeEffectTickBegin'];
      const center = parser.getSmoke(index)?.detonationPos;
      if (begin && center) {
        const startTick = tick + begin - (serverTick ?? tick);
        const endTick = startTick + rate * 20;
        const cloud: SandboxSmoke = { id: g.id, team: side(owner), position: center, startTick, endTick, radius: 144,
          opacity: Math.max(0, Math.min(1, (tick - startTick) / rate, (endTick - tick) / (2 * rate))) };
        const dye = smoke['CSmokeGrenadeProjectile.m_vSmokeColor'];
        if (dye?.every(c => c >= 0 && c <= 255)) {
          cloud.color = [Math.round(dye[0]) / 255, Math.round(dye[1]) / 255, Math.round(dye[2]) / 255];
        }
        interactions.apply(cloud, tick, rate);
        smokes.push(cloud);
        continue;
      }
      if (g.end !== undefined && g.end < tick) continue;
      const position = g.impact ?? origin(name, props);
      const trail = [...(g.last?.trail ?? []).slice(1 - GRENADE_TRAIL_SAMPLES), position];
      g.last = { id: g.id, type: props['CMolotovProjectile.m_bIsIncGrenade'] ? 'incendiary' : g.type,
        position, throwerName: owner?.name, throwerTeam: side(owner), trail, detonated: g.end === tick };
      grenades.push(g.last);
    }
    for (const g of retired.values()) {
      if (!g.last || (!g.impact && g.end !== tick)) continue;
      const position = g.impact ?? g.last.position;
      grenades.push({ ...g.last, position, detonated: true,
        trail: [...(g.last.trail ?? []).slice(1 - GRENADE_TRAIL_SAMPLES), position] });
    }
    retired.clear();
    const infernos: SandboxInferno[] = parser.findEntities('CInferno').map(({ entityId, properties: p }) => {
      const begin = p['CInferno.m_nFireEffectTickBegin'];
      const startTick = begin ? tick + begin - (serverTick ?? tick) : tick;
      const positions = (p['CInferno.m_firePositions'] ?? []).slice(0, p['CInferno.m_fireCount'])
        .filter((v, i) => v && p['CInferno.m_bFireIsBurning']?.[i] !== false)
        .map(([x, y, z]) => ({ x, y, z }));
      return { id: String(entityId), positions, startTick, endTick: startTick + 7 * rate };
    });
    const bomb = readBomb(parser, players, tick, rate, now);
    if (!sites) {
      const resource = parser.findEntities('CCSPlayerResource')[0]?.properties;
      const a = resource?.['CCSPlayerResource.m_bombsiteCenterA'];
      const b = resource?.['CCSPlayerResource.m_bombsiteCenterB'];
      if (a?.some(Boolean) && b?.some(Boolean)) {
        sites = { A: { x: a[0], y: a[1], z: a[2] }, B: { x: b[0], y: b[1], z: b[2] } };
      }
    }
    kills = kills.filter(k => tick - k.tick < 6 * rate);
    traces = traces.filter(t => tick - t.tick < t.ttlSec * rate);
    emit({ tick, tickRate: rate, matchTimeSec: tick / rate,
      serverTimeMs: epoch ? epoch + 1000 * tick / rate : now * 1000,
      observer: readObserver(parser, controllers, players),
      players, grenades, smokes, infernos, bomb, killFeed: kills.slice(),
      tracers: traces.map(t => ({ ...t, ttlSec: t.ttlSec - (tick - t.tick) / rate })),
      score: { ...score(parser, map, now, bomb), sites } });
  });
  return parser;
}
