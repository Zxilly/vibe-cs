import { DemoReader, EntityMode, TeamNumber, entityIdFromHandle, type Player } from 'cs2parser/browser';
import { SmokeInteractions } from './smokeInteractions';
import { GRENADE_TRAIL_SAMPLES } from '../types/sandbox';
import type {
  GrenadeType, MatchScore, SandboxBomb, SandboxFrame, SandboxGrenade, SandboxInferno,
  SandboxKillEvent, SandboxObserver, SandboxPlayer, SandboxSmoke, SandboxTracer, TeamSide, Vec3,
} from '../types/sandbox';

const entities = EntityMode.gameplayWith(['CCSObserverPawn']);
type Reader = DemoReader<typeof entities>;
const types = new Map<string, GrenadeType>([
  ['CSmokeGrenadeProjectile', 'smoke'], ['CHEGrenadeProjectile', 'he'],
  ['CFlashbangProjectile', 'flash'], ['CMolotovProjectile', 'molotov'], ['CDecoyProjectile', 'decoy'],
]);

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
  const over = rules?.phase === 'postgame' || props?.['CCSGameRulesProxy.CCSGameRules.m_iRoundWinStatus'];
  const roundPhase = !rules || rules.isWarmup ? 'warmup' : rules.phase === 'halftime' ? 'halftime'
    : over ? 'over' : rules.isFreezePeriod ? 'freezetime' : bomb?.state === 'planted' ? 'bomb_planted' : 'live';
  let remaining = rules ? rules.roundStartTime + rules.roundTime - now : 0;
  if (roundPhase === 'bomb_planted') remaining = bomb?.fuseTimeRemainingSec ?? 0;
  if (roundPhase === 'warmup') remaining = (props?.['CCSGameRulesProxy.CCSGameRules.m_fWarmupPeriodEnd'] ?? now) - now;
  if (roundPhase === 'freezetime') remaining = (rules?.roundStartTime ?? now) - now;
  if (roundPhase === 'over' || roundPhase === 'halftime') remaining = 0;
  return {
    ctScore: ct?.score ?? 0, tScore: t?.score ?? 0,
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
  const firing = new Map<number, number>();
  const flashes = new Map<number, { onset: number; end: number }>();
  const projectiles = new Map<number, { id: string; type: GrenadeType; trail: Vec3[]; end?: number }>();
  parser.on('header', h => { map = h.map_name; });
  parser.on('serverinfo', info => {
    map = info.map_name || map;
    if (info.tick_interval) rate = Math.round(1 / info.tick_interval);
  });
  parser.on('broadcastsync', s => {
    map = s.map;
    rate = s.tps;
    epoch = Date.now() - 1000 * (s.rtdelay + s.tick / rate);
  });
  parser.on('net_Tick', msg => { serverTick = msg.tick; });
  parser.on('entitycreated', ([index, , , name, serial]) => {
    const type = types.get(name);
    if (type) projectiles.set(index, { id: `${index}:${serial}`, type, trail: [] });
  });
  parser.on('entitydeleted', id => { projectiles.delete(id); });
  const events = parser.gameEvents;
  events.on('grenade_flight_end', e => {
    const g = projectiles.get(e.entityid);
    if (g) g.end = parser.currentTick;
  });
  events.on('round_start', () => {
    kills = []; traces = []; planter = undefined; flashes.clear(); firing.clear();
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
    if (e.player) firing.set(e.player.userSlot, parser.currentTick + rate * 0.1);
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
    if (tick < 0) return;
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
      const steamId = p.steamId;
      const inventory = p.inventory;
      const c4 = inventory?.items.find(item => item.className === 'CC4');
      const arming = c4 && parser.getEntity(c4.entityId, 'CC4')?.['CC4.m_bStartedArming'];
      players.push({
        id: steamId && steamId !== '0' ? steamId : `slot:${slot}`, slot, steamId, name: p.name, team,
        position: pawn.position, ...pawn.eyeAngles, health: pawn.health, armor: pawn.armor,
        hasHelmet: pawn.hasHelmet, hasDefuser: pawn.hasDefuser, hasBomb: Boolean(c4), alive: pawn.isAlive,
        activeWeapon: inventory?.activeItem?.name ?? '', money: p.money, kills: p.kills,
        deaths: p.deaths, assists: p.assists, colorIndex: p.color,
        flashDuration: Math.max(0, ((flashes.get(slot)?.end ?? 0) - tick) / rate),
        flashOnsetTick: flashes.get(slot)?.onset,
        isScoped: pawn.isScoped, isDucking: Boolean(pawn.flags & 2 ||
          props?.['CCSPlayerPawn.CCSPlayer_MovementServices.m_bDucking'] ||
          props?.['CCSPlayerPawn.CCSPlayer_MovementServices.m_bDucked']),
        isPlanting: Boolean(arming || planter === slot), isDefusing: pawn.isDefusing,
        isShooting: (firing.get(slot) ?? -1) >= tick,
      });
    }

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
      const handle = entityIdFromHandle(Number(props[`${name}.m_hThrower`] ?? -1));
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
      const position = origin(name, props);
      g.trail = [...g.trail.slice(1 - GRENADE_TRAIL_SAMPLES), position];
      grenades.push({ id: g.id, type: props['CMolotovProjectile.m_bIsIncGrenade'] ? 'incendiary' : g.type,
        position, throwerName: owner?.name, throwerTeam: side(owner), trail: g.trail, detonated: g.end === tick });
    }
    const infernos: SandboxInferno[] = parser.findEntities('CInferno').map(({ entityId, properties: p }) => {
      const begin = p['CInferno.m_nFireEffectTickBegin'];
      const startTick = begin ? tick + begin - (serverTick ?? tick) : tick;
      const positions = (p['CInferno.m_firePositions'] ?? []).slice(0, p['CInferno.m_fireCount'])
        .filter((v, i) => v && p['CInferno.m_bFireIsBurning']?.[i] !== false)
        .map(([x, y, z]) => ({ x, y, z }));
      return { id: String(entityId), positions, startTick, endTick: startTick + 7 * rate };
    });
    const bomb = readBomb(parser, players, tick, rate, now);
    kills = kills.filter(k => tick - k.tick < 6 * rate);
    traces = traces.filter(t => tick - t.tick < t.ttlSec * rate);
    emit({ tick, tickRate: rate, matchTimeSec: tick / rate,
      serverTimeMs: epoch ? epoch + 1000 * tick / rate : now * 1000,
      observer: readObserver(parser, controllers, players),
      players, grenades, smokes, infernos, bomb, killFeed: kills.slice(),
      tracers: traces.map(t => ({ ...t, ttlSec: t.ttlSec - (tick - t.tick) / rate })),
      score: score(parser, map, now, bomb) });
  });
  return parser;
}
