import {
  CONCURRENT_TASK_COUNT,
  MONTAGE_DURATION_SECONDS,
  REGULATION_ROUNDS,
} from './densityConstants';
import type { Engagement } from './map/EngagementLayer';
import type { HeatSample } from './map/heatBinning';
import type { PlayerPath, PathSample } from './map/PathLayer';
import type { FocusedPlayer } from './match/MatchContextBar';
import type {
  EvidenceItem,
  HighlightCandidate,
  MatchPeriod,
  RoundSummary,
} from './match/types';
import type { EvidenceKind, HighlightKind, RoundEndReason, RoundWinner } from './match/matchEnums';
import type { FilmFrame, MediaClip } from './media/types';
import type { TaskLogEntry, TaskSummary } from './task/types';

/* ── match and directory builders ────────────────────────────────────────── */

/**
 * A full round strip. Winners alternate on a 5/3 rhythm rather than randomly so
 * that a snapshot is stable and both winner rules appear in every row of a
 * wrapped strip; every fifth round is a key round, which is the densest the
 * two-rule cell ever gets.
 */
const REASON_CYCLE: readonly RoundEndReason[] = [
  'elimination',
  'bomb-exploded',
  'bomb-defused',
  'time-expired',
  'elimination',
  'unknown',
];

export function makeRounds(count: number): readonly RoundSummary[] {
  let teamA = 0;
  let teamB = 0;
  return Array.from({ length: count }, (_, index) => {
    const number = index + 1;
    const winner: RoundWinner = index % 8 < 5 ? 'a' : 'b';
    if (winner === 'a') teamA += 1;
    else teamB += 1;
    return {
      number,
      winner,
      reason: REASON_CYCLE[index % REASON_CYCLE.length] ?? 'unknown',
      startTick: 6000 * number,
      endTick: 6000 * number + 5200,
      teamAScore: teamA,
      teamBScore: teamB,
      ...(number % 5 === 0 ? { key: true } : {}),
    };
  });
}

/** Halves plus overtimes, in the order `Scoreboard` prints them. */
export function makePeriods(count: number): readonly MatchPeriod[] {
  return Array.from({ length: count }, (_, index) => {
    const overtime = index >= 2;
    return {
      id: `period-${String(index + 1)}`,
      label: overtime ? `加时 ${String(index - 1)}` : index === 0 ? '上半' : '下半',
      teamAScore: 6 + index,
      teamBScore: 6 + ((index + 1) % 3),
      ...(overtime ? { overtime: true } : {}),
    };
  });
}

const EVIDENCE_KIND_CYCLE: readonly EvidenceKind[] = ['kill', 'death', 'utility', 'objective', 'round'];

/**
 * Evidence rows at their worst: every optional field present, and the free-text
 * ones long enough that a row without truncation would push its neighbours off
 * the panel. A density fixture that used short strings would prove nothing.
 */
export function makeEvidence(count: number, options: { readonly rounds?: number } = {}): readonly EvidenceItem[] {
  const rounds = options.rounds ?? REGULATION_ROUNDS;
  return Array.from({ length: count }, (_, index) => ({
    id: `ev-${String(index)}`,
    tick: 6000 + index * 137,
    kind: EVIDENCE_KIND_CYCLE[index % EVIDENCE_KIND_CYCLE.length] ?? 'kill',
    actor: `Kael-${String(index % 10)}`,
    target: `Sable-${String((index + 3) % 10)}`,
    weapon: 'AK-47',
    description: '穿墙击杀 · 爆头 · 命中时处于闪盲状态',
    context: 'A 点连接处 · 距离 12.4m · 经击杀事件验证的交战轴 · 低血量 剩余 11 HP',
    round: (index % rounds) + 1,
    matchLabel: 'Aurora vs Meridian · Mirage · 2026-08-14',
    annotation: { label: index % 3 === 0 ? '已处理' : '待处理', resolved: index % 3 === 0 },
    tickRate: 64,
  }));
}

const HIGHLIGHT_KIND_CYCLE: readonly HighlightKind[] = ['clutch', 'multi-kill', 'wallbang', 'match-point'];

export function makeHighlights(count: number): readonly HighlightCandidate[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `hl-${String(index)}`,
    kind: HIGHLIGHT_KIND_CYCLE[index % HIGHLIGHT_KIND_CYCLE.length] ?? 'clutch',
    playerId: `player-${String(index % 10)}`,
    label: '1v3 残局',
    round: (index % REGULATION_ROUNDS) + 1,
    subject: `Kael-${String(index % 10)}`,
    description: '三杀后拆包，剩余 1.8 秒；进入残局时己方仅剩 1 人，由逐回合阵容真值确认',
    startTick: 148_920 + index * 900,
    endTick: 150_440 + index * 900,
    tags: ['赛点', '经济翻盘'],
    tickRate: 64,
  }));
}

/** 聚焦选手 chips. A focus set cannot exceed the roster — see `MATCH_ROSTER_SIZE`. */
export function makeFocusedPlayers(count: number): readonly FocusedPlayer[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `player-${String(index)}`,
    name: `Kael-${String(index)}`,
    ...(index === 0 ? { primary: true } : {}),
  }));
}

/** One row of 「02 Demo 资料库」 / 「06 玩家目录」, as a plain record a table maps. */
export interface DensityTableRow {
  readonly id: string;
  readonly title: string;
  readonly map: string;
  readonly playedAt: string;
  readonly durationLabel: string;
  readonly rounds: number;
  readonly source: string;
  readonly tags: string;
  readonly status: string;
}

export function makeLibraryRows(count: number): readonly DensityTableRow[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `demo-${String(index)}`,
    title: `Aurora vs Meridian · 第 ${String(index + 1)} 场 · 一个长到必须截断的比赛名`,
    map: 'Mirage',
    playedAt: '2026-08-14 21:35',
    durationLabel: '38 分 12 秒',
    rounds: REGULATION_ROUNDS,
    source: index % 4 === 0 ? '监听目录 · D:\\CS2\\replays' : 'Steam 比赛历史',
    tags: '排位 · 已标记 · 待复盘',
    status: index % 7 === 0 ? '未分析' : '已分析',
  }));
}

export function makePlayerRows(count: number): readonly DensityTableRow[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `player-${String(index)}`,
    title: `Kael-${String(index)}`,
    map: 'Mirage',
    playedAt: '2026-08-14',
    durationLabel: '18 场',
    rounds: REGULATION_ROUNDS,
    source: 'Aurora',
    tags: '狙击手 · 指挥',
    status: '已分析',
  }));
}

/* ── tasks ───────────────────────────────────────────────────────────────── */

const TASK_KIND_CYCLE = ['recording', 'analysis', 'montage', 'export', 'download'] as const;

/**
 * A task record list: `running` at the head, then a mix of terminal states, with
 * `CONCURRENT_TASK_COUNT` of them still going. Failures carry a recovery action
 * because `TaskSummary` will not compile without one.
 */
export function makeTasks(count: number, options: { readonly running?: number } = {}): readonly TaskSummary[] {
  const running = options.running ?? CONCURRENT_TASK_COUNT;
  const noop = (): void => {};

  return Array.from({ length: count }, (_, index): TaskSummary => {
    const kind = TASK_KIND_CYCLE[index % TASK_KIND_CYCLE.length] ?? 'recording';
    const base = {
      id: `#A-${String(2481 - index)}`,
      kind,
      subject: `Kael_Mirage_1v3_第 ${String(index + 1)} 版_一个会把标题挤出去的很长的目标名`,
      startedAt: '2026-08-14T09:12:00.000Z',
      durationMs: 401_000 + index * 1000,
      note: '4 个片段',
    } as const;

    if (index < running) {
      return {
        ...base,
        status: 'running',
        stage: { id: 'capture', label: '准备回放', index: 3, count: 6 },
        progress: { completed: 2, total: 6, unit: 'clips' },
      };
    }
    if (index % 9 === 0) {
      return {
        ...base,
        status: 'failed',
        failure: {
          reason: 'disk-space',
          impact: '影响范围：仅这一次导出，工程与素材已保留。释放 4.2 GB 后可重试。',
          recovery: { label: '释放空间', onAction: noop },
        },
      };
    }
    return {
      ...base,
      status: 'succeeded',
      artifacts: [{ id: `out-${String(index)}`, label: `Kael_Mirage_1v3_${String(index)}.mp4`, href: '#' }],
    };
  });
}

export function makeTaskLog(count: number): readonly TaskLogEntry[] {
  const stages = ['启动', '跳转', '采集', '稳定', '编码', '发布'] as const;
  return Array.from({ length: count }, (_, index) => ({
    id: `log-${String(index)}`,
    at: '2026-08-14T09:12:00.000Z',
    message: `${stages[index % stages.length] ?? '采集'} · 片段 ${String(Math.floor(index / stages.length) + 1)} 完成 · 3.0 秒`,
    ...(index % stages.length === 5 ? { emphasis: true } : {}),
  }));
}

/* ── media ───────────────────────────────────────────────────────────────── */

export function makeClips(count: number): readonly MediaClip[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `clip-${String(index)}`,
    title: `Mirage 1v3 残局 · 第 ${String(index + 1)} 段 · 一个长到必须截断的片段标题`,
    durationSeconds: 12 + (index % 7) * 5.5,
    subtitle: `Kael · R${String((index % REGULATION_ROUNDS) + 1)} · 拆包 · 穿墙`,
    ...(index % 11 === 10 ? { status: 'missing' as const } : {}),
  }));
}

export function makeFilmFrames(count: number, durationSeconds = MONTAGE_DURATION_SECONDS): readonly FilmFrame[] {
  const step = count <= 1 ? 0 : durationSeconds / (count - 1);
  return Array.from({ length: count }, (_, index) => ({ time: index * step }));
}

/**
 * Peaks for a full montage. One value per 1/50th of a second is what
 * `waveformPeaks.downsamplePeaks` is meant to be handed; the shape is a slow
 * beat so the envelope is not a flat band.
 */
export function makePeaks(durationSeconds = MONTAGE_DURATION_SECONDS, perSecond = 50): readonly number[] {
  const length = Math.round(durationSeconds * perSecond);
  return Array.from({ length }, (_, index) => Math.sin(index / 7) * (0.35 + 0.65 * Math.abs(Math.cos(index / 400))));
}

/* ── map ─────────────────────────────────────────────────────────────────── */

/**
 * Heat samples spread over the artwork's unit square in world units, using a
 * 1:1 calibration so a test can reason about where a sample lands. The spread
 * is deterministic (a coprime stride, not a random walk) so a bin count is
 * reproducible across runs.
 */
export function makeHeatSamples(count: number, overviewSize = 1024): readonly HeatSample[] {
  return Array.from({ length: count }, (_, index) => ({
    x: ((index * 37) % overviewSize),
    y: overviewSize - ((index * 61) % overviewSize),
    weight: 1,
  }));
}

export function makePlayerPaths(
  pathCount: number,
  sampleCount: number,
  overviewSize = 1024,
): readonly PlayerPath[] {
  return Array.from({ length: pathCount }, (_, pathIndex) => {
    const samples: PathSample[] = Array.from({ length: sampleCount }, (_, sampleIndex) => ({
      x: (pathIndex * 13 + sampleIndex * 3) % overviewSize,
      y: overviewSize - ((pathIndex * 29 + sampleIndex * 5) % overviewSize),
      tick: 6000 + sampleIndex * 64,
    }));
    return {
      playerId: `player-${String(pathIndex)}`,
      playerName: `Kael-${String(pathIndex % 10)}`,
      side: pathIndex % 2 === 0 ? ('CT' as const) : ('T' as const),
      samples,
    };
  });
}

export function makeEngagements(count: number, overviewSize = 1024): readonly Engagement[] {
  return Array.from({ length: count }, (_, index) => ({
    id: `duel-${String(index)}`,
    tick: 6000 + index * 211,
    round: (index % REGULATION_ROUNDS) + 1,
    attacker: {
      playerId: `player-${String(index % 10)}`,
      playerName: `Kael-${String(index % 10)}`,
      x: (index * 41) % overviewSize,
      y: overviewSize - ((index * 17) % overviewSize),
      side: 'CT' as const,
    },
    victim: {
      playerId: `player-${String((index + 5) % 10)}`,
      playerName: `Sable-${String((index + 5) % 10)}`,
      x: (index * 23 + 90) % overviewSize,
      y: overviewSize - ((index * 53 + 120) % overviewSize),
      side: 'T' as const,
    },
    weapon: 'ak47',
    ...(index % 6 === 0 ? { throughWall: true } : {}),
    ...(index % 4 === 0 ? { headshot: true } : {}),
  }));
}
