import { t } from '@lingui/core/macro';
import type {
  AppConfig,
  AudioAnalysisOptions,
  DemoRecord,
  MatchAnalysisRecord,
  RecordedClipRecord,
} from '../dto';
import type { AnalysisWorkspace, DemoSummary, RecordedClip } from '../viewModels';
import { DesktopError } from './transport';

export function normalizeDemo(record: DemoRecord): DemoSummary {
  const wire = record as unknown as Record<string, unknown>;
  if (!Array.isArray(record.players) || Object.hasOwn(wire, 'player_names')) {
    throw new DesktopError(
      'Demo response does not match the current contract.',
      502,
      'INVALID_DEMO_CONTRACT',
    );
  }
  const statusMap: Record<DemoRecord['status'], DemoSummary['status']> = {
    discovered: 'pending',
    indexing: 'pending',
    ready: 'ready',
    analyzing: 'parsing',
    failed: 'error',
    missing: 'error',
  };
  return {
    id: record.id,
    path: record.path,
    filename: record.file_name,
    display_name: record.display_name,
    map_name: record.map_name ?? 'unknown',
    match_date: record.match_date,
    cataloged_at: record.created_at,
    duration_seconds: record.duration_seconds ?? 0,
    total_rounds: record.total_rounds ?? 0,
    score_team_a: record.team_a_score,
    score_team_b: record.team_b_score,
    team_a_name: record.team_a_name?.trim() || null,
    team_b_name: record.team_b_name?.trim() || null,
    status: statusMap[record.status],
    lifecycle_status: record.status,
    players: record.players,
    source: record.source === 'watch' || record.source === 'upload' ? record.source : 'local',
    remark: record.remark,
    updated_at: record.updated_at,
  };
}

export function normalizeSide(value: string | number): 'A' | 'B' | null {
  const side = String(value).trim().toLocaleUpperCase().replaceAll('_', '-');
  if (side === 'A' || side === 'T' || side === 'TERRORIST' || side === '2') return 'A';
  if (side === 'B' || side === 'CT' || side === 'COUNTER-TERRORIST' || side === '3') return 'B';
  return null;
}

function requireSide(value: string | number): 'A' | 'B' {
  const side = normalizeSide(value);
  if (!side) throw new DesktopError(t`分析响应包含未知阵营：${String(value)}`, 502, 'INVALID_TEAM_SIDE');
  return side;
}

export function normalizeAnalysis(record: MatchAnalysisRecord): AnalysisWorkspace {
  if (
    !Object.hasOwn(record, 'verified_total_ticks')
    || !Object.hasOwn(record, 'insights')
    || record.insights == null
  ) {
    throw new DesktopError(
      'Analysis response does not match the current contract.',
      502,
      'INVALID_ANALYSIS_CONTRACT',
    );
  }
  const highlightCategory = (kind: MatchAnalysisRecord['highlights'][number]['kind']) => {
    if (kind === 'clutch') return 'clutch' as const;
    if (kind === 'multi_kill') return 'multi-kill' as const;
    if (kind === 'timeline') return 'utility' as const;
    return 'entry' as const;
  };
  return {
    demo_id: record.demo_id,
    map_name: record.map_name,
    tick_rate: record.tick_rate,
    duration_seconds: record.duration_seconds,
    teams: record.teams.map((team) => ({ ...team, side: normalizeSide(team.side) ?? team.side })),
    insights: record.insights,
    players: record.players.map((player) => ({
      id: player.steam_id,
      name: player.name,
      team: requireSide(player.team),
      kills: player.kills,
      deaths: player.deaths,
      assists: player.assists,
      headshot_rate: player.kills > 0 ? player.headshots / player.kills : 0,
      kill_death_ratio: player.kill_death_ratio,
      adr: player.adr,
    })),
    rounds: record.rounds.map((round) => ({
      number: round.number,
      winner: requireSide(round.winner),
      reason: round.reason,
      start_tick: round.start_tick,
      end_tick: round.end_tick,
      team_a_score: round.team_a_score,
      team_b_score: round.team_b_score,
      events: round.events,
    })),
    highlights: record.highlights.map((highlight) => ({
      id: highlight.id,
      label: highlight.title,
      category: highlightCategory(highlight.kind),
      kind: highlight.kind,
      description: highlight.description,
      tags: highlight.tags,
      victims: highlight.victims,
      player_id: highlight.player_id,
      round: highlight.round,
      start_tick: highlight.start_tick,
      end_tick: highlight.end_tick,
      confidence: highlight.score,
    })),
  };
}

export function normalizeRecordedClip(record: RecordedClipRecord): RecordedClip {
  return {
    id: record.id,
    title: record.title,
    player_name: record.player_name ?? t`未知玩家`,
    map_name: record.map_name || 'unknown',
    duration_seconds: record.duration_seconds,
    created_at: record.created_at,
    stream_url: record.stream_url,
  };
}

export function configUpdatePayload(config: AppConfig): AppConfig {
  return {
    locale: config.locale,
    theme: config.theme,
    update_manifest_url: config.update_manifest_url,
    data_dir: config.data_dir,
    demo_watch_paths: config.demo_watch_paths,
    cs2_path: config.cs2_path,
    steam_path: config.steam_path,
    steam: config.steam,
    steam_has_web_api_key: config.steam_has_web_api_key,
    steam_has_authentication_code: config.steam_has_authentication_code,
    steam_has_share_code: config.steam_has_share_code,
    llm: config.llm,
    llm_has_api_key: config.llm_has_api_key,
    clear_llm_api_key: config.clear_llm_api_key,
    recording: {
      pre_roll_seconds: config.recording.pre_roll_seconds,
      post_roll_seconds: config.recording.post_roll_seconds,
      resolution: config.recording.resolution,
      fps: config.recording.fps,
      show_radar: config.recording.show_radar,
      show_hud: config.recording.show_hud,
      voice: config.recording.voice,
      camera_fov: config.recording.camera_fov,
      viewmodel_fov: config.recording.viewmodel_fov,
      flash_alpha: config.recording.flash_alpha,
    },
  };
}

export const DEFAULT_AUDIO_ANALYSIS_OPTIONS: AudioAnalysisOptions = {
  sample_rate: 11_025,
  maximum_duration_seconds: 30 * 60,
  maximum_beats: 4_096,
  maximum_onsets: 4_096,
  energy_points: 512,
  maximum_sections: 24,
};
