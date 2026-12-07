import type {
  AgentSessionPage,
  AgentSessionStorageStats,
  AgentStatus,
  AgentWorkspaceSettings,
  AppConfig,
  DemoRecord,
  HlaeStatus,
  LlmReviewRequest,
  LlmReviewResult,
  PlayerDirectoryPage,
  PlayerHeatmap,
  PlayerMapPage,
  PlayerMatchPage,
} from '../../shared/desktop/dto';
import { DATA_DIR, DEMOS, MOCK_SHA256, NOW, analysisOf } from './libraryFixtures';

function player(
  steamId: string,
  name: string,
  team: string,
  aliases: readonly string[],
  stats: { matches: number; kills: number; deaths: number; assists: number; headshots: number; adr: number; kd: number },
): PlayerDirectoryPage['items'][number] {
  return {
    steam_id: steamId,
    name,
    aliases: [...aliases],
    aliases_total: aliases.length,
    last_team: team,
    last_match_date: '2026-08-13T15:05:00Z',
    last_cataloged_at: '2026-08-13T15:58:00Z',
    stats: {
      matches: stats.matches,
      kills: stats.kills,
      deaths: stats.deaths,
      assists: stats.assists,
      headshots: stats.headshots,
      damage: Math.round(stats.adr * stats.matches * 24),
      average_adr: stats.adr,
      average_kill_death_ratio: stats.kd,
    },
    steam: {
      state: 'unavailable',
      persona_name: null,
      real_name: null,
      profile_url: null,
      country_code: null,
      persona_state: null,
      last_logoff: null,
      created_at: null,
      avatar_url: null,
      reason: '浏览器模式没有 Steam Web API 凭据。',
    },
  };
}

export const PLAYERS: PlayerDirectoryPage = {
  items: [
    player('76561197960266729', 's1mple', 'NAVI', ['s1mple-', 'seized'], { matches: 12, kills: 291, deaths: 208, assists: 54, headshots: 141, adr: 91.3, kd: 1.40 }),
    player('76561197960266730', 'ropz', 'FaZe', [], { matches: 11, kills: 244, deaths: 201, assists: 61, headshots: 120, adr: 78.4, kd: 1.21 }),
    player('76561197960266731', 'ZywOo', 'Vitality', ['zywoo'], { matches: 10, kills: 252, deaths: 178, assists: 44, headshots: 108, adr: 88.1, kd: 1.42 }),
    player('76561197960266732', 'NiKo', 'G2', [], { matches: 10, kills: 231, deaths: 195, assists: 49, headshots: 117, adr: 79.6, kd: 1.18 }),
    player('76561197960266733', 'b1t', 'NAVI', [], { matches: 12, kills: 238, deaths: 214, assists: 58, headshots: 129, adr: 74.2, kd: 1.11 }),
  ],
  total: 5,
  page: 1,
  page_size: 20,
  coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
};

export const COVERAGE = PLAYERS.coverage;

export function playerMatches(steamId: string): PlayerMatchPage {
  const rows = DEMOS.filter((demo) => demo.status === 'ready').map((demo, index) => ({
    demo_id: demo.id,
    demo_name: demo.display_name,
    map_name: demo.map_name,
    match_date: demo.match_date,
    cataloged_at: demo.created_at,
    team: index % 2 === 0 ? 'A' : 'B',
    kills: 24 - index * 3,
    deaths: 17 + index,
    assists: 5 + index,
    headshots: 12 - index,
    damage: 2_180 - index * 140,
    adr: 90.8 - index * 5.4,
    kill_death_ratio: 1.41 - index * 0.12,
  }));
  return { steam_id: steamId, items: rows, total: rows.length, page: 1, page_size: 20, coverage: COVERAGE };
}

export function playerMaps(steamId: string): PlayerMapPage {
  const rows = ['de_mirage', 'de_inferno', 'de_ancient'].map((mapName, index) => ({
    map_name: mapName,
    stats: {
      matches: 5 - index,
      kills: 118 - index * 24,
      deaths: 92 - index * 18,
      assists: 21 - index * 4,
      headshots: 57 - index * 11,
      damage: 9_640 - index * 1_900,
      average_adr: 89.4 - index * 6.2,
      average_kill_death_ratio: 1.38 - index * 0.11,
    },
  }));
  return { steam_id: steamId, items: rows, total: rows.length, page: 1, page_size: 20, coverage: COVERAGE };
}

export function playerHeatmap(steamId: string, mapName: string): PlayerHeatmap {
  const demoId = (DEMOS[0] as DemoRecord).id;
  const points = Array.from({ length: 36 }, (_unused, index) => {
    const round = (index % 18) + 1;
    const tick = 12_000 + index * 3_100;
    const kind = index % 3 === 0 ? ('deaths' as const) : ('kills' as const);
    const evidenceId = `demo:${demoId}/event:${kind}-${index}`;
    const parameters = new URLSearchParams({
      demo: demoId,
      round: String(round),
      tick: String(tick),
      evidence: evidenceId,
      player: steamId,
      tab: 'rounds',
    });
    const replay = new URLSearchParams(parameters);
    replay.set('tab', 'replay');
    return {
      demo_id: demoId,
      evidence_id: evidenceId,
      round,
      tick,
      kind,
      x: Math.round(Math.cos(index) * 900 + (index - 18) * 22),
      y: Math.round(Math.sin(index) * 900 - (index - 18) * 17),
      floor: 0,
      analysis_href: `/analysis?${parameters.toString()}`,
      replay_href: `/analysis?${replay.toString()}`,
    };
  });
  return {
    steam_id: steamId,
    map_name: mapName,
    points,
    total: points.length,
    maximum_points: 5_000,
    complete: true,
    coverage: COVERAGE,
  };
}

export const AGENT_STATUS: AgentStatus = {
  runtimeAvailable: true,
  configured: true,
  provider: 'anthropic',
  model: 'claude-opus-5',
  streaming: true,
};

export const AGENT_SESSIONS: AgentSessionPage = {
  items: [
    {
      id: 'sess-1',
      title: 'Mirage 残局集锦',
      created_at: '2026-08-14T20:02:00Z',
      updated_at: '2026-08-15T09:20:00Z',
      entry_count: 12,
    },
    {
      id: 'sess-2',
      title: 'Inferno 香蕉道复盘',
      created_at: '2026-08-13T16:40:00Z',
      updated_at: '2026-08-13T18:11:00Z',
      entry_count: 7,
    },
  ],
  total: 2,
};

export const AGENT_SETTINGS: AgentWorkspaceSettings = {
  session_retention: { mode: 'recent_count', count: 50 },
  show_evidence_reads: false,
  default_video_seconds: 180,
  default_camera_style: 'pov',
  commentary_tone: 'professional',
};

export const AGENT_STORAGE: AgentSessionStorageStats = {
  session_count: 2,
  entry_count: 19,
  conversation_bytes: 184_320,
  oldest_session_at: '2026-08-13T16:40:00Z',
  newest_session_at: '2026-08-14T20:02:00Z',
};

export const CONFIG: AppConfig = {
  theme: 'system',
  update_manifest_url: '',
  demo_watch_paths: ['D:\\CS2\\demos'],
  locale: 'zh-CN',
  data_dir: DATA_DIR,
  cs2_path: 'D:\\Steam\\steamapps\\common\\Counter-Strike Global Offensive',
  steam_path: 'D:\\Steam',
  steam: {
    steam_id: '76561197960266729',
    web_api_key: '',
    authentication_code: '',
    known_share_code: '',
    maximum_results: 50,
  },
  steam_has_web_api_key: true,
  steam_has_authentication_code: true,
  steam_has_share_code: true,
  llm: {
    provider: 'anthropic',
    model: 'claude-opus-5',
    base_url: '',
    api_key: '',
    prompt: '',
    parameter_style: 'openai',
    parameters: {},
  },
  llm_has_api_key: true,
  clear_llm_api_key: false,
  recording: {
    pre_roll_seconds: 3,
    post_roll_seconds: 2,
    resolution: '1920x1080',
    fps: 60,
    show_radar: true,
    camera_fov: 90,
    viewmodel_fov: 68,
    flash_alpha: 0.4,
    show_hud: true,
    voice: 'all_players',
  },
};

export const HLAE: HlaeStatus = {
  available: true,
  executable: `${DATA_DIR}\\tools\\hlae\\HLAE.exe`,
  source2_hook: `${DATA_DIR}\\tools\\hlae\\AfxHookSource2.dll`,
  source: 'managed',
  managed_release: {
    version: '2.152.0',
    archive_sha256: 'a91d2f4c8e0b5537',
    signing_fingerprint: '9F3C 20A1 77BD',
    prepared: true,
  },
  messages: [],
  cs2_executable: 'D:\\Steam\\steamapps\\common\\Counter-Strike Global Offensive\\game\\bin\\win64\\cs2.exe',
  launch_profile_ready: true,
  automatic_launch_enabled: false,
  safety_boundary: {
    insecure_mode_required: true,
    vac_servers_prohibited: true,
    demo_playback_only: true,
  },
};

export function matchReviewOf(demoId: string, rawBody: unknown): LlmReviewResult {
  const request = (rawBody ?? {}) as Partial<LlmReviewRequest>;
  const analysis = analysisOf(demoId);
  const highlightIds = Array.isArray(request.highlight_ids) && request.highlight_ids.length > 0
    ? request.highlight_ids
    : analysis.highlights.map((item) => item.id);
  const eventIds = analysis.rounds
    .flatMap((round) => round.events.map((event) => event.id))
    .slice(0, 4);
  const evidenceIds = highlightIds.length > 0 ? highlightIds : eventIds;
  return {
    demo_id: analysis.demo_id,
    scope: request.scope ?? 'match',
    player_id: request.player_id ?? null,
    highlight_ids: highlightIds,
    tone: request.tone ?? 'analytical',
    commentary: '本场前半段在中路控图与道具衔接上偏慢，第 19 回合残局后经济与补枪节奏明显改善。建议重点复盘手枪局与下半场关键长枪回合的交叉架枪站位。',
    evidence_ids: evidenceIds,
    evidence_sha256: MOCK_SHA256,
    provider: CONFIG.llm.provider,
    model: CONFIG.llm.model,
    generated_at: NOW,
    cached: false,
  };
}
