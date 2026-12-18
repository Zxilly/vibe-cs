import type {
  AnalysisRunDetail,
  DemoMetadata,
  DemoRecord,
  MatchAnalysisRecord,
  MatchHistoryItem,
  Paginated,
  RadarOverviewRecord,
  ReviewTag,
  RoundReviewMetadata,
} from '../../shared/desktop/dto';

export const NOW = '2026-08-15T09:41:00Z';
export const DATA_DIR = 'C:\\Users\\demo\\AppData\\Roaming\\vibe-cs';
export const MOCK_SHA256 = 'a'.repeat(64);

export const RECORDING_JOB = 'aa111111-1111-4111-8111-111111111111';
export const ANALYSIS_RUN = 'bb222222-2222-4222-8222-222222222222';
export const EXPORT_JOB = 'cc333333-3333-4333-8333-333333333333';
export const DOWNLOAD_JOB = 'dd444444-4444-4444-8444-444444444444';
export const FAILED_ANALYSIS_RUN = 'ee555555-5555-4555-8555-555555555555';
export const COMPLETED_ANALYSIS_RUN = 'ab777777-7777-4777-8777-777777777777';
export const FAILED_RECORDING_JOB = 'ff666666-6666-4666-8666-666666666666';
export const FACEIT_DEMO = '9a17c5e2-44d4-4a6e-9d21-6b0f1a2c3d44';
export const NAVI_DEMO = '3f2c9a10-11d4-4a6e-9d21-6b0f1a2c3d41';

export function paged<T>(items: readonly T[]): Paginated<T> {
  return { items: [...items], total: items.length, page: 1, page_size: 20 };
}

export const DEMOS: DemoRecord[] = [
  {
    id: '3f2c9a10-11d4-4a6e-9d21-6b0f1a2c3d41',
    path: 'D:\\CS2\\demos\\navi-vs-faze-mirage.dem',
    file_name: 'navi-vs-faze-mirage.dem',
    display_name: 'NAVI vs FaZe · Mirage',
    source: 'local',
    status: 'ready',
    map_name: 'de_mirage',
    match_date: '2026-08-11T18:20:00Z',
    duration_seconds: 2_744,
    total_rounds: 24,
    team_a_name: 'NAVI',
    team_b_name: 'FaZe',
    team_a_score: 13,
    team_b_score: 11,
    players: ['s1mple', 'b1t', 'Aleksib', 'jL', 'iM'],
    remark: '半场落后 3 分后连下五局。',
    content_sha256: 'b1f0c9a2e4d7',
    file_size: 214_884_352,
    created_at: '2026-08-11T19:02:00Z',
    updated_at: '2026-08-14T10:15:00Z',
  },
  {
    id: '5b81e4c7-22d4-4a6e-9d21-6b0f1a2c3d42',
    path: 'D:\\CS2\\demos\\vitality-vs-g2-inferno.dem',
    file_name: 'vitality-vs-g2-inferno.dem',
    display_name: 'Vitality vs G2 · Inferno',
    source: 'watch',
    status: 'analyzing',
    map_name: 'de_inferno',
    match_date: '2026-08-13T15:05:00Z',
    duration_seconds: 3_120,
    total_rounds: 26,
    team_a_name: 'Vitality',
    team_b_name: 'G2',
    team_a_score: 14,
    team_b_score: 12,
    players: ['ZywOo', 'apEX', 'flameZ', 'mezii', 'NiKo'],
    remark: '',
    content_sha256: '7c33ab910de5',
    file_size: 248_512_000,
    created_at: '2026-08-13T15:58:00Z',
    updated_at: '2026-08-15T09:12:00Z',
  },
  {
    id: '7d40b2f9-33d4-4a6e-9d21-6b0f1a2c3d43',
    path: 'D:\\CS2\\demos\\scrim-ancient-0812.dem',
    file_name: 'scrim-ancient-0812.dem',
    display_name: '队内训练赛 · Ancient',
    source: 'upload',
    status: 'ready',
    map_name: 'de_ancient',
    match_date: '2026-08-12T12:00:00Z',
    duration_seconds: 1_980,
    total_rounds: 18,
    team_a_name: null,
    team_b_name: null,
    team_a_score: 10,
    team_b_score: 8,
    players: ['s1mple', 'b1t', 'Aleksib'],
    remark: 'B 点默认下包点位复盘。',
    content_sha256: '2ee4180fbc77',
    file_size: 158_334_976,
    created_at: '2026-08-12T12:44:00Z',
    updated_at: '2026-08-12T12:44:00Z',
  },
  {
    id: '9a17c5e2-44d4-4a6e-9d21-6b0f1a2c3d44',
    path: 'E:\\replays\\faceit-nuke-0809.dem',
    file_name: 'faceit-nuke-0809.dem',
    display_name: 'FACEIT 排位 · Nuke',
    source: 'local',
    status: 'failed',
    map_name: 'de_nuke',
    match_date: '2026-08-09T21:35:00Z',
    duration_seconds: null,
    total_rounds: null,
    team_a_name: null,
    team_b_name: null,
    team_a_score: null,
    team_b_score: null,
    players: [],
    remark: '',
    content_sha256: null,
    file_size: 96_468_992,
    created_at: '2026-08-09T22:10:00Z',
    updated_at: '2026-08-10T08:02:00Z',
  },
  {
    id: 'c6e2f80b-55d4-4a6e-9d21-6b0f1a2c3d45',
    path: 'E:\\replays\\premier-dust2-0805.dem',
    file_name: 'premier-dust2-0805.dem',
    display_name: 'Premier · Dust II',
    source: 'local',
    status: 'discovered',
    map_name: 'de_dust2',
    match_date: '2026-08-05T20:10:00Z',
    duration_seconds: null,
    total_rounds: null,
    team_a_name: null,
    team_b_name: null,
    team_a_score: null,
    team_b_score: null,
    players: [],
    remark: '',
    content_sha256: null,
    file_size: 187_301_888,
    created_at: '2026-08-05T20:58:00Z',
    updated_at: '2026-08-05T20:58:00Z',
  },
];

export const REVIEW_TAGS: ReviewTag[] = [
  { id: '11111111-1111-4111-8111-111111111101', name: '突破', color: '#3d6b8c', created_at: NOW, updated_at: NOW },
  { id: '11111111-1111-4111-8111-111111111102', name: '残局', color: '#a8622c', created_at: NOW, updated_at: NOW },
  { id: '11111111-1111-4111-8111-111111111103', name: '道具', color: '#4f7a4a', created_at: NOW, updated_at: NOW },
];

export const ANALYSIS_RUN_DETAILS: Record<string, AnalysisRunDetail> = {
  [ANALYSIS_RUN]: {
    run: {
      id: ANALYSIS_RUN,
      demo_id: '5b81e4c7-22d4-4a6e-9d21-6b0f1a2c3d42',
      input_sha256: MOCK_SHA256,
      input_size: 248_512_000,
      status: 'running',
      stage: 'parser_running',
      error: null,
      error_code: null,
      created_at: '2026-08-15T09:05:00Z',
      updated_at: '2026-08-15T09:39:00Z',
    },
    events: [
      { run_id: ANALYSIS_RUN, sequence: 0, stage: 'validating_input', message_code: 'input_validation_started', detail: null, created_at: '2026-08-15T09:05:00Z' },
      { run_id: ANALYSIS_RUN, sequence: 1, stage: 'parser_queued', message_code: 'input_verified', detail: null, created_at: '2026-08-15T09:05:02Z' },
      { run_id: ANALYSIS_RUN, sequence: 2, stage: 'parser_running', message_code: 'parser_started', detail: null, created_at: '2026-08-15T09:05:05Z' },
    ],
    result_available: false,
  },
  [FAILED_ANALYSIS_RUN]: {
    run: {
      id: FAILED_ANALYSIS_RUN,
      demo_id: FACEIT_DEMO,
      input_sha256: MOCK_SHA256,
      input_size: 96_468_992,
      status: 'failed',
      stage: 'failed',
      error: 'Demo 解析器在第 14 回合读到损坏的数据包，分析已停止。',
      error_code: 'dependency_failed',
      created_at: '2026-08-10T07:55:00Z',
      updated_at: '2026-08-10T08:02:00Z',
    },
    events: [
      { run_id: FAILED_ANALYSIS_RUN, sequence: 0, stage: 'validating_input', message_code: 'input_validation_started', detail: null, created_at: '2026-08-10T07:55:00Z' },
      { run_id: FAILED_ANALYSIS_RUN, sequence: 1, stage: 'parser_queued', message_code: 'input_verified', detail: null, created_at: '2026-08-10T07:55:02Z' },
      { run_id: FAILED_ANALYSIS_RUN, sequence: 2, stage: 'parser_running', message_code: 'parser_started', detail: null, created_at: '2026-08-10T07:55:06Z' },
      { run_id: FAILED_ANALYSIS_RUN, sequence: 3, stage: 'failed', message_code: 'failed', detail: 'Demo 解析器在第 14 回合读到损坏的数据包，分析已停止。', created_at: '2026-08-10T08:02:00Z' },
    ],
    result_available: false,
  },
  [COMPLETED_ANALYSIS_RUN]: {
    run: {
      id: COMPLETED_ANALYSIS_RUN,
      demo_id: NAVI_DEMO,
      input_sha256: MOCK_SHA256,
      input_size: 214_884_352,
      status: 'completed',
      stage: 'completed',
      error: null,
      error_code: null,
      created_at: '2026-08-11T18:40:00Z',
      updated_at: '2026-08-11T18:52:00Z',
    },
    events: [
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 0, stage: 'validating_input', message_code: 'input_validation_started', detail: null, created_at: '2026-08-11T18:40:00Z' },
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 1, stage: 'parser_queued', message_code: 'input_verified', detail: null, created_at: '2026-08-11T18:40:02Z' },
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 2, stage: 'parser_running', message_code: 'parser_started', detail: null, created_at: '2026-08-11T18:40:06Z' },
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 3, stage: 'verifying_input_after_parse', message_code: 'input_revalidation_started', detail: null, created_at: '2026-08-11T18:49:10Z' },
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 4, stage: 'projecting', message_code: 'projection_started', detail: null, created_at: '2026-08-11T18:49:15Z' },
      { run_id: COMPLETED_ANALYSIS_RUN, sequence: 5, stage: 'completed', message_code: 'completed', detail: null, created_at: '2026-08-11T18:52:00Z' },
    ],
    result_available: true,
  },
};

export function demoMetadataOf(demoId: string): DemoMetadata {
  const demo = DEMOS.find((item) => item.id === demoId);
  return {
    demo_id: demoId,
    match_source: demo?.id === FACEIT_DEMO ? 'faceit' : 'valve',
    comment: demo?.remark ?? '',
    tags: demo?.id === NAVI_DEMO ? [REVIEW_TAGS[1]!] : [],
    updated_at: demo?.updated_at ?? NOW,
  };
}

export function roundMetadataOf(demoId: string, round: number): RoundReviewMetadata {
  return {
    demo_id: demoId,
    source_sha256: MOCK_SHA256,
    round,
    comment: round === 19 ? 'A 点残局三次卡位，最后穿墙完成收尾。' : '',
    tags: round === 19 ? [REVIEW_TAGS[1]!] : [],
    updated_at: NOW,
  };
}

export function radarMetadataOf(mapName: string): RadarOverviewRecord {
  const transforms: Record<string, RadarOverviewRecord['transform']> = {
    de_mirage: { pos_x: -3230, pos_y: 1713, scale: 5, rotate: false, zoom: null },
    de_inferno: { pos_x: -2087, pos_y: 3870, scale: 4.9, rotate: false, zoom: null },
    de_ancient: { pos_x: -2953, pos_y: 2164, scale: 5, rotate: false, zoom: null },
    de_nuke: { pos_x: -3453, pos_y: 2887, scale: 7, rotate: false, zoom: null },
    de_dust2: { pos_x: -2476, pos_y: 3239, scale: 4.4, rotate: false, zoom: null },
  };
  return {
    map_name: mapName,
    transform: transforms[mapName] ?? { pos_x: -3230, pos_y: 1713, scale: 5, rotate: false, zoom: null },
    image_url: null,
    image_mime: null,
    browser_displayable: false,
  };
}

export function analysisOf(demoId: string): MatchAnalysisRecord {
  const source = DEMOS.find((demo) => demo.id === demoId) ?? DEMOS[0]!;
  const teamA = ['s1mple', 'b1t', 'Aleksib', 'jL', 'iM'];
  const teamB = ['ropz', 'karrigan', 'rain', 'frozen', 'broky'];
  const tickRate = 64;
  const roundCount = source.total_rounds ?? 24;
  const targetA = source.team_a_score ?? 13;
  const aWinsLast = targetA > (source.team_b_score ?? 11);
  const aBeforeLast = targetA - Number(aWinsLast);
  let scoreA = 0;
  let scoreB = 0;
  const rounds = Array.from({ length: roundCount }, (_unused, index) => {
    const number = index + 1;
    const aWins = index === roundCount - 1 ? aWinsLast : Math.floor((index + 1) * aBeforeLast / (roundCount - 1)) > Math.floor(index * aBeforeLast / (roundCount - 1));
    if (aWins) scoreA += 1; else scoreB += 1;
    return {
      number,
      start_tick: 10_000 + index * 7_400,
      end_tick: 10_000 + index * 7_400 + 6_100,
      winner: aWins ? 'A' : 'B',
      reason: aWins ? 'elimination' : 'bomb_defused',
      team_a_score: scoreA,
      team_b_score: scoreB,
      events: [],
    };
  });
  const stats = (name: string, index: number, side: 'A' | 'B') => ({
    steam_id: `7656119796026${6729 + index}`,
    spectator_slot: index + 1,
    name,
    team: side,
    kills: 24 - index * 2,
    deaths: 15 + index,
    assists: 6 - Math.floor(index / 2),
    headshots: 12 - index,
    damage: 2_140 - index * 120,
    adr: 89.2 - index * 5.1,
    kill_death_ratio: Number(((24 - index * 2) / (15 + index)).toFixed(2)),
    score: 62 - index * 4,
  });
  return {
    demo_id: source.id,
    map_name: source.map_name ?? 'de_mirage',
    tick_rate: tickRate,
    duration_seconds: source.duration_seconds ?? 2_744,
    timeline_events: {},
    verified_total_ticks: (source.duration_seconds ?? 2_744) * tickRate,
    teams: [
      { name: source.team_a_name ?? 'A 队', side: 'A', score: source.team_a_score ?? 13, players: teamA },
      { name: source.team_b_name ?? 'B 队', side: 'B', score: source.team_b_score ?? 11, players: teamB },
    ],
    players: [
      ...teamA.map((name, index) => stats(name, index, 'A')),
      ...teamB.map((name, index) => stats(name, index + 5, 'B')),
    ],
    rounds,
    highlights: [
      {
        id: 'hl-1',
        player_id: '76561197960266729',
        round: 19,
        start_tick: 143_200,
        end_tick: 145_600,
        kind: 'clutch',
        title: '第 19 回合 1v3',
        description: '连续三次开镜命中，最后一枪穿墙。',
        score: 0.94,
        tags: ['残局', 'AWP'],
        victims: ['ropz', 'rain', 'broky'],
      },
      {
        id: 'hl-2',
        player_id: '76561197960266733',
        round: 7,
        start_tick: 55_400,
        end_tick: 57_100,
        kind: 'multi_kill',
        title: '第 7 回合 4 杀',
        description: 'A 大道闪光后强攻，四杀开局。',
        score: 0.81,
        tags: ['突破'],
        victims: ['karrigan', 'frozen', 'broky', 'rain'],
      },
    ],
    insights: {
      round_economy: rounds.map((round, index) => ({
        round: round.number, freeze_end_tick: round.start_tick + 960,
        team_equipment: [
          { team: 'A', buy_type: index % 12 === 0 ? 'pistol' : (['full_buy', 'semi_buy', 'full_buy', 'full_buy', 'eco', 'full_buy'] as const)[index % 6]!, side: index < 12 ? 'T' : 'CT', equipment_value: index % 12 === 0 ? 3_500 : [24_200, 8_600, 26_400, 22_500, 4_200, 25_800][index % 6]! },
          { team: 'B', buy_type: index % 12 === 0 ? 'pistol' : (['full_buy', 'full_buy', 'force_buy', 'semi_buy', 'full_buy', 'full_buy'] as const)[index % 6]!, side: index < 12 ? 'CT' : 'T', equipment_value: index % 12 === 0 ? 3_600 : [23_800, 25_200, 7_400, 21_800, 26_600, 24_200][index % 6]! },
        ],
        teams: ['CT', 'T'].map((team) => ({ team, purchase_count: 10, items: [], spend: 15_000 })),
        unattributed_purchase_count: 0,
      })),
      player_utility: [],
      matchups: [],
      availability: {
        purchase_events: { available: true, reason: null },
        purchase_spend: { available: true, reason: null },
        utility_events: { available: false, reason: '浏览器模式没有采样这份数据。' },
        utility_damage: { available: false, reason: '浏览器模式没有采样这份数据。' },
        flash_effects: { available: false, reason: '浏览器模式没有采样这份数据。' },
        matchups: { available: false, reason: '浏览器模式没有采样这份数据。' },
      },
    },
  };
}

export const MATCH_HISTORY: MatchHistoryItem[] = [
  {
    id: 'mh-1',
    steam_id: '76561197960266729',
    match_id: 'match-9921',
    outcome_id: 'outcome-9921',
    token: 4_412_887,
    map_name: 'de_dust2',
    played_at: '2026-08-05T20:10:00Z',
    score: '13 : 9',
    result: 'win',
    demo_status: 'failed',
    demo_id: null,
    last_error: 'Valve 回放服务器超时。',
    synced_at: '2026-08-14T19:52:00Z',
    updated_at: '2026-08-14T19:52:00Z',
  },
  {
    id: 'mh-2',
    steam_id: '76561197960266729',
    match_id: 'match-9908',
    outcome_id: 'outcome-9908',
    token: 4_412_101,
    map_name: 'de_mirage',
    played_at: '2026-08-11T18:20:00Z',
    score: '13 : 11',
    result: 'win',
    demo_status: 'downloaded',
    demo_id: '3f2c9a10-11d4-4a6e-9d21-6b0f1a2c3d41',
    last_error: null,
    synced_at: '2026-08-14T19:52:00Z',
    updated_at: '2026-08-14T19:52:00Z',
  },
  {
    id: 'mh-3',
    steam_id: '76561197960266729',
    match_id: 'match-9884',
    outcome_id: 'outcome-9884',
    token: 4_411_540,
    map_name: 'de_anubis',
    played_at: '2026-08-02T19:44:00Z',
    score: '7 : 13',
    result: 'loss',
    demo_status: 'available',
    demo_id: null,
    last_error: null,
    synced_at: '2026-08-14T19:52:00Z',
    updated_at: '2026-08-14T19:52:00Z',
  },
];
