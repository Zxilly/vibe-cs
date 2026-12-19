import type {
  AnalysisRun,
  AnalysisRunDetail,
  CosmeticPlan,
  CosmeticRewriteRequest,
  CosmeticRewriteResponse,
  DemoMetadata,
  DemoMetadataBatchUpdate,
  DemoPlaybackLaunch,
  DemoPlaybackOptions,
  DemoPlaybackStop,
  DemoQuery,
  DemoRecord,
  DemoTimelineEvents,
  DemoUpdate,
  DemoWatchStatus,
  HeatPointRecord,
  LlmReviewRequest,
  LlmReviewResult,
  MapGeometryCacheSummary,
  MatchAnalysisRecord,
  Paginated,
  PlayerDirectoryPage,
  PlayerHeatmap,
  PlayerMapPage,
  PlayerMatchPage,
  PlayerProfile,
  RadarOverviewRecord,
  ReviewMetadataUpdate,
  ReviewTag,
  ReviewTagCreate,
  RoundReviewMetadata,
  ScanResult,
} from '../dto';
import { normalizeAnalysis, normalizeDemo } from './normalizers';
import { REPLAY_PREPARATION_TIMEOUT_MS, queryString, request, requestBinary } from './transport';

export const analysisCommands = {
  listDemos: async (query: DemoQuery, signal?: AbortSignal) => {
    const page = await request<Paginated<DemoRecord>>(
      `/demos/compact${queryString({
        search: query.search,
        match_source: query.match_source,
        tag_id: query.tag_id,
        map_name: query.map_name,
        status: query.status,
        sort: query.sort,
        page: query.page,
        page_size: query.page_size,
      })}`,
      { signal },
    );
    return { ...page, items: page.items.map(normalizeDemo) };
  },
  /** Every distinct map in the catalogue, sorted — the library's 地图 filter. */
  listDemoMapNames: (signal?: AbortSignal) => request<string[]>('/demos/maps', { signal }),
  getDemo: async (id: string, signal?: AbortSignal) => {
    const record = await request<DemoRecord>(`/demos/${encodeURIComponent(id)}`, { signal });
    return normalizeDemo(record);
  },
  getDemoWatchStatus: (signal?: AbortSignal) =>
    request<DemoWatchStatus>('/demos/watch/status', { signal }),
  rescanDemoWatch: () =>
    request<DemoWatchStatus>('/demos/watch/rescan', { method: 'POST', body: {} }),
  importDemoPaths: (paths: string[]) =>
    request<ScanResult>('/demos/import', {
      method: 'POST',
      body: { paths, source: 'local' },
      timeoutMs: 600_000,
    }),
  updateDemo: async (id: string, update: DemoUpdate) => {
    const record = await request<DemoRecord>(`/demos/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: update,
    });
    return normalizeDemo(record);
  },
  getDemoMetadata: (id: string, signal?: AbortSignal) =>
    request<DemoMetadata>(`/demos/${encodeURIComponent(id)}/metadata`, { signal }),
  updateDemoMetadataBatch: (update: DemoMetadataBatchUpdate) =>
    request<DemoMetadata[]>('/demos/metadata/batch', { method: 'POST', body: update }),
  exportDemos: (format: 'json' | 'xlsx', query: DemoQuery, signal?: AbortSignal) =>
    requestBinary(`/demos/export${queryString({
      format,
      search: query.search,
      match_source: query.match_source,
      tag_id: query.tag_id,
      map_name: query.map_name,
      status: query.status,
      sort: query.sort,
    })}`, signal),
  listReviewTags: (signal?: AbortSignal) =>
    request<ReviewTag[]>('/review-tags', { signal }),
  createReviewTag: (input: ReviewTagCreate) =>
    request<ReviewTag>('/review-tags', { method: 'POST', body: input }),
  deleteDemo: (id: string) =>
    request<void>(`/demos/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listPlayers: (
    query: {
      search?: string;
      page?: number;
      page_size?: number;
      sort: 'player' | 'team' | 'matches' | 'kd' | 'kills' | 'deaths' | 'assists' | 'headshots' | 'adr' | 'damage' | 'last_match';
      direction: 'asc' | 'desc';
    },
    signal?: AbortSignal,
  ) => request<PlayerDirectoryPage>(
    `/players${queryString({
      search: query.search,
      page: query.page,
      page_size: query.page_size,
      sort: query.sort,
      direction: query.direction,
    })}`,
    { signal },
  ),
  getPlayer: (steamId: string, signal?: AbortSignal) =>
    request<PlayerProfile>(`/players/${encodeURIComponent(steamId)}`, { signal }),
  getRoundReviewMetadata: (demoId: string, round: number, signal?: AbortSignal) =>
    request<RoundReviewMetadata>(
      `/demos/${encodeURIComponent(demoId)}/rounds/${round}/metadata`,
      { signal },
    ),
  updateRoundReviewMetadata: (
    demoId: string,
    round: number,
    update: ReviewMetadataUpdate,
    signal?: AbortSignal,
  ) => request<RoundReviewMetadata>(
    `/demos/${encodeURIComponent(demoId)}/rounds/${round}/metadata`,
    { method: 'PUT', body: update, signal },
  ),
  listPlayerMatches: (
    steamId: string,
    query: { page: number; page_size: number },
    signal?: AbortSignal,
  ) => request<PlayerMatchPage>(
    `/players/${encodeURIComponent(steamId)}/matches${queryString(query)}`,
    { signal },
  ),
  listPlayerMaps: (
    steamId: string,
    query: { page: number; page_size: number },
    signal?: AbortSignal,
  ) => request<PlayerMapPage>(
    `/players/${encodeURIComponent(steamId)}/maps${queryString(query)}`,
    { signal },
  ),
  getPlayerHeatmap: (
    steamId: string,
    query: { map: string; kind: 'all' | 'kills' | 'deaths' },
    signal?: AbortSignal,
  ) => request<PlayerHeatmap>(
    `/players/${encodeURIComponent(steamId)}/heatmap${queryString(query)}`,
    { signal },
  ),
  playDemo: (id: string, options: DemoPlaybackOptions = {}) =>
    request<DemoPlaybackLaunch>(
      `/demos/${encodeURIComponent(id)}/play`,
      { method: 'POST', body: options, timeoutMs: 600_000 },
    ),
  stopPlayback: () =>
    request<DemoPlaybackStop>('/playback/stop', { method: 'POST', body: {}, timeoutMs: 15_000 }),
  startAnalysisRun: (id: string, signal?: AbortSignal) =>
    request<AnalysisRun>(`/demos/${encodeURIComponent(id)}/analysis-runs`, {
      method: 'POST',
      signal,
    }),
  getActiveAnalysisRun: (id: string, signal?: AbortSignal) =>
    request<AnalysisRunDetail>(`/demos/${encodeURIComponent(id)}/analysis-runs/active`, { signal }),
  getAnalysisRun: (id: string, signal?: AbortSignal) =>
    request<AnalysisRunDetail>(`/analysis-runs/${encodeURIComponent(id)}`, { signal }),
  cancelAnalysisRun: (id: string, signal?: AbortSignal) =>
    request<AnalysisRunDetail>(`/analysis-runs/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      signal,
      timeoutMs: null,
    }),
  getAnalysis: async (id: string, signal?: AbortSignal) => {
    const record = await request<MatchAnalysisRecord>(
      `/demos/${encodeURIComponent(id)}/analysis`,
      { signal },
    );
    return normalizeAnalysis(record);
  },
  reviewDemo: (id: string, body: LlmReviewRequest, signal?: AbortSignal) =>
    request<LlmReviewResult>(`/demos/${encodeURIComponent(id)}/review`, {
      method: 'POST',
      body,
      signal,
      timeoutMs: 60_000,
    }),
  listCosmeticPlans: (id: string, signal?: AbortSignal) =>
    request<CosmeticPlan[]>(`/demos/${encodeURIComponent(id)}/cosmetics/plans`, { signal }),
  rewriteCosmetics: (id: string, body: CosmeticRewriteRequest) =>
    request<CosmeticRewriteResponse>(`/demos/${encodeURIComponent(id)}/cosmetics/rewrite`, {
      method: 'POST',
      body,
      timeoutMs: 600_000,
    }),
  getTimelineEvents: (id: string, signal?: AbortSignal) =>
    request<DemoTimelineEvents>(`/demos/${encodeURIComponent(id)}/timeline-events`, { signal }),
  getDemoPreviewThumbnail: (
    id: string,
    params: {
      tick: number;
      player_id?: string | undefined;
      camera_style?: string | undefined;
      camera_fingerprint?: string | undefined;
      width?: number | undefined;
      height?: number | undefined;
    },
    signal?: AbortSignal,
  ) =>
    requestBinary(
      `/demos/${encodeURIComponent(id)}/preview-thumbnail${queryString({
        tick: Math.max(0, Math.round(params.tick)),
        player_id: params.player_id,
        camera_style: params.camera_style,
        camera_fingerprint: params.camera_fingerprint,
        width: params.width,
        height: params.height,
      })}`,
      signal,
      { timeoutMs: 15_000, maximumMebibytes: 4 },
    ),
  getReplayBinary: (id: string, signal?: AbortSignal) =>
    requestBinary(`/demos/${encodeURIComponent(id)}/replay.bin`, signal, { timeoutMs: REPLAY_PREPARATION_TIMEOUT_MS }),
  mapGeometryCache: (signal?: AbortSignal) =>
    request<MapGeometryCacheSummary>('/source-assets/map-geometry', { signal, timeoutMs: null }),
  clearMapGeometryCache: () =>
    request<void>('/source-assets/map-geometry', { method: 'DELETE', timeoutMs: null }),
  getHeatmap: (id: string, signal?: AbortSignal) =>
    request<HeatPointRecord[]>(`/demos/${encodeURIComponent(id)}/heatmap`, { signal }),
  getHudIcons: (signal?: AbortSignal) =>
    request<Record<string, string>>('/source-assets/hud-icons', { signal }),
  getRadarOverview: (mapName: string, signal?: AbortSignal) =>
    request<RadarOverviewRecord>(`/maps/${encodeURIComponent(mapName)}/radar/metadata`, { signal }),
};
