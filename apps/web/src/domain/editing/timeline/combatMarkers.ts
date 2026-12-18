import type {
  DemoTimelineEvents,
  TimelineClip,
  TimelineEvent,
} from '../../../shared/desktop/dto';
import type { AnalysisWorkspace } from '../../../shared/desktop/viewModels';
import { captureStartTick, clipLocalTimeAtSourceTime } from './interactionSpeed';

export interface CombatMarker {
  readonly id: string;
  readonly kind: 'kills' | 'deaths' | 'shots';
  readonly time: number;
  readonly tick: number;
  readonly clipId: string;
  readonly name: string;
  /** 1-based kill sequence inside the clip when the clip contains multiple kills (e.g. 2 -> 2K). */
  readonly multiKillIndex: number | null;
  /** Total visible kills inside the clip when >= 2. */
  readonly multiKillTotal: number | null;
  readonly headshot: boolean;
  readonly penetrated: boolean;
  readonly weapon: string | null;
  readonly playerName: string | null;
  readonly opponentName: string | null;
}

const WEAPON_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  ak47: 'AK-47',
  awp: 'AWP',
  m4a1: 'M4A4',
  m4a1_silencer: 'M4A1-S',
  deagle: 'Desert Eagle',
  usp_silencer: 'USP-S',
  hkp2000: 'P2000',
  glock: 'Glock-18',
  ssg08: 'SSG 08',
  famas: 'FAMAS',
  galilar: 'Galil AR',
  aug: 'AUG',
  sg556: 'SG 553',
  mp9: 'MP9',
  mac10: 'MAC-10',
  mp7: 'MP7',
  mp5sd: 'MP5-SD',
  ump45: 'UMP-45',
  p90: 'P90',
  p250: 'P250',
  tec9: 'Tec-9',
  fiveseven: 'Five-SeveN',
  cz75a: 'CZ75-Auto',
  elite: 'Dual Berettas',
  xm1014: 'XM1014',
  mag7: 'MAG-7',
  nova: 'Nova',
  sawedoff: 'Sawed-Off',
  hegrenade: 'HE',
  inferno: 'Molotov',
  molotov: 'Molotov',
  incgrenade: 'Incendiary',
  knife: 'Knife',
  taser: 'Zeus x27',
};

export function formatCombatWeaponLabel(weapon: string | null | undefined): string | null {
  if (weapon == null) return null;
  const normalized = weapon.trim().replace(/^weapon_/u, '').toLocaleLowerCase();
  if (normalized === '') return null;
  if (normalized.startsWith('knife')) return 'Knife';
  return WEAPON_DISPLAY_NAMES[normalized] ?? normalized.replaceAll('_', ' ').toUpperCase();
}

interface DemoCombatLookup {
  readonly playerNames: ReadonlyMap<string, string>;
  readonly killEvents: readonly TimelineEvent[];
}

function buildDemoCombatLookup(analysis: AnalysisWorkspace | undefined): DemoCombatLookup | null {
  if (analysis === undefined) return null;
  const playerNames = new Map<string, string>();
  for (const player of analysis.players ?? []) {
    if (player.id && player.name) playerNames.set(player.id, player.name);
  }
  const killEvents: TimelineEvent[] = [];
  for (const round of analysis.rounds ?? []) {
    for (const event of round.events ?? []) {
      if (event.kind === 'kill') killEvents.push(event);
    }
  }
  return { playerNames, killEvents };
}

function findMatchingKillEvent(
  lookup: DemoCombatLookup | null,
  kind: 'kills' | 'deaths',
  playerId: string,
  tick: number,
): TimelineEvent | null {
  if (lookup === null) return null;
  const matchesPlayer = (event: TimelineEvent) => (
    kind === 'kills' ? event.actor === playerId : event.target === playerId
  );
  const exact = lookup.killEvents.find((event) => event.tick === tick && matchesPlayer(event));
  if (exact !== undefined) return exact;
  return lookup.killEvents.find((event) => Math.abs(event.tick - tick) <= 1 && matchesPlayer(event)) ?? null;
}

/** Use the same source origin as tactical playback. Exclude the outgoing edge of a split. */
export function timelineCombatMarkers(
  clips: readonly TimelineClip[],
  events: Readonly<Record<string, DemoTimelineEvents | undefined>>,
  analyses?: Readonly<Record<string, AnalysisWorkspace | undefined>>,
): CombatMarker[] {
  const lookups = new Map<string, DemoCombatLookup | null>();
  const lookupForDemo = (demoId: string): DemoCombatLookup | null => {
    if (lookups.has(demoId)) return lookups.get(demoId) ?? null;
    const built = buildDemoCombatLookup(analyses?.[demoId]);
    lookups.set(demoId, built);
    return built;
  };

  const markers: CombatMarker[] = [];
  for (const clip of clips) {
    const { capture_intent: intent, placement } = clip;
    if (!intent || !placement.enabled || placement.frame_hold_source_time !== null) continue;
    const demo = events[intent.demo_id];
    const player = demo?.players[intent.player_id];
    if (!demo || !player) continue;
    const lookup = lookupForDemo(intent.demo_id);
    const playerName = lookup?.playerNames.get(intent.player_id) ?? null;
    const origin = captureStartTick(intent, demo.tick_rate);

    const clipKills: Array<{ readonly index: number; readonly tick: number; readonly time: number }> = [];
    for (const [index, tick] of player.kills.entries()) {
      const source = (tick - origin) / demo.tick_rate;
      if (placement.reverse
        ? source <= placement.source_in || source > placement.source_out
        : source < placement.source_in || source >= placement.source_out) continue;
      clipKills.push({ index, tick, time: placement.start + clipLocalTimeAtSourceTime(clip, source) });
    }
    clipKills.sort((left, right) => left.time - right.time || left.tick - right.tick);
    const multiKillTotal = clipKills.length >= 2 ? clipKills.length : null;
    for (const [order, entry] of clipKills.entries()) {
      const detail = findMatchingKillEvent(lookup, 'kills', intent.player_id, entry.tick);
      const opponentId = detail?.target ?? null;
      markers.push({
        id: `${clip.id}:kills:${entry.index}`,
        kind: 'kills',
        time: entry.time,
        tick: entry.tick,
        clipId: clip.id,
        name: clip.name,
        multiKillIndex: multiKillTotal === null ? null : order + 1,
        multiKillTotal,
        headshot: detail?.headshot === true,
        penetrated: detail?.penetrated === true,
        weapon: formatCombatWeaponLabel(detail?.weapon),
        playerName,
        opponentName: opponentId === null ? null : lookup?.playerNames.get(opponentId) ?? null,
      });
    }

    for (const kind of ['deaths', 'shots'] as const) {
      for (const [index, tick] of player[kind].entries()) {
        const source = (tick - origin) / demo.tick_rate;
        if (placement.reverse
          ? source <= placement.source_in || source > placement.source_out
          : source < placement.source_in || source >= placement.source_out) continue;
        const time = placement.start + clipLocalTimeAtSourceTime(clip, source);
        const detail = kind === 'deaths' ? findMatchingKillEvent(lookup, 'deaths', intent.player_id, tick) : null;
        const opponentId = detail?.actor ?? null;
        markers.push({
          id: `${clip.id}:${kind}:${index}`,
          kind,
          time,
          tick,
          clipId: clip.id,
          name: clip.name,
          multiKillIndex: null,
          multiKillTotal: null,
          headshot: detail?.headshot === true,
          penetrated: detail?.penetrated === true,
          weapon: formatCombatWeaponLabel(detail?.weapon),
          playerName,
          opponentName: opponentId === null ? null : lookup?.playerNames.get(opponentId) ?? null,
        });
      }
    }
  }
  return markers.toSorted((a, b) => a.time - b.time);
}
