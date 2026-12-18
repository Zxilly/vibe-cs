import { parseAnalysisRun, parseAnalysisRunDetail } from '../analysisRunContract';
import { parseDemoMetadata, parseDemoMetadataBatch } from '../demoMetadataContract';
import { parseLineupDirectoryPage, parseLineupMapPage } from '../lineupContract';
import {
  parsePlayerComparison,
  parsePlayerDirectoryPage,
  parsePlayerHeatmap,
  parsePlayerMapPage,
  parsePlayerMatchPage,
  parsePlayerProfile,
} from '../playerContract';
import {
  parsePlayerReviewMetadata,
  parseReviewTag,
  parseReviewTagCatalog,
  parseRoundReviewMetadata,
} from '../reviewMetadataContract';
import type {
  AnalysisRun,
  AnalysisRunDetail,
  AvatarCacheCleanup,
  AvatarCacheStatus,
  CosmeticCatalog,
  CosmeticInspectionReport,
  CosmeticPlan,
  CosmeticRewriteRequest,
  CosmeticRewriteResponse,
  DemoMetadata,
  DemoMetadataBatchUpdate,
  DemoMetadataUpdate,
  DemoPlaybackLaunch,
  DemoPlaybackOptions,
  DemoPlaybackPreflight,
  DemoPlaybackStatus,
  DemoPlaybackStop,
  DemoQuery,
  DemoRecord,
  DemoTimelineEvents,
  DemoUpdate,
  DemoWatchStatus,
  HeatPointRecord,
  LineupDirectoryPage,
  LineupMapPage,
  LlmReviewRequest,
  LlmReviewResult,
  MapGeometryCacheSummary,
  MatchAnalysisRecord,
  Paginated,
  PlayerComparison,
  PlayerDirectoryPage,
  PlayerHeatmap,
  PlayerMapPage,
  PlayerMatchPage,
  PlayerProfile,
  PlayerReviewMetadata,
  RadarOverviewRecord,
  ReplayCacheCleanup,
  ReplayCacheStatus,
  ReviewMetadataUpdate,
  ReviewTag,
  ReviewTagCreate,
  RoundReviewMetadata,
  ScanResult,
} from '../dto';
import { normalizeAnalysis, normalizeDemo } from './normalizers';
import { REPLAY_PREPARATION_TIMEOUT_MS, desktopMediaUrl, queryString, request, requestBinary } from './transport';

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
  scanDemos: (paths: string[] = []) =>
    request<ScanResult>('/demos/scan', {
      method: 'POST',
      body: { paths, recursive: true },
    }),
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
  getDemoMetadata: async (id: string, signal?: AbortSignal): Promise<DemoMetadata> =>
    parseDemoMetadata(
      await request<unknown>(`/demos/${encodeURIComponent(id)}/metadata`, { signal }),
      id,
    ),
  updateDemoMetadata: async (id: string, update: DemoMetadataUpdate): Promise<DemoMetadata> =>
    parseDemoMetadata(
      await request<unknown>(`/demos/${encodeURIComponent(id)}/metadata`, {
        method: 'PUT',
        body: update,
      }),
      id,
    ),
  updateDemoMetadataBatch: async (update: DemoMetadataBatchUpdate): Promise<DemoMetadata[]> =>
    parseDemoMetadataBatch(
      await request<unknown>('/demos/metadata/batch', { method: 'POST', body: update }),
      update.demo_ids,
    ),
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
  listReviewTags: async (signal?: AbortSignal): Promise<ReviewTag[]> =>
    parseReviewTagCatalog(await request<unknown>('/review-tags', { signal })),
  createReviewTag: async (input: ReviewTagCreate): Promise<ReviewTag> =>
    parseReviewTag(await request<unknown>('/review-tags', { method: 'POST', body: input })),
  updateReviewTag: async (id: string, input: ReviewTagCreate): Promise<ReviewTag> =>
    parseReviewTag(await request<unknown>(`/review-tags/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: input,
    })),
  deleteReviewTag: (id: string) =>
    request<void>(`/review-tags/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  deleteDemo: (id: string) =>
    request<void>(`/demos/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listLineups: async (query: { search: string; page: number; page_size: number }, signal?: AbortSignal) =>
    parseLineupDirectoryPage(await request<LineupDirectoryPage>(
      `/lineups${queryString(query)}`, { signal },
    )),
  listLineupMaps: async (lineupId: string, query: { page: number; page_size: number }, signal?: AbortSignal) =>
    parseLineupMapPage(await request<LineupMapPage>(
      `/lineups/${encodeURIComponent(lineupId)}/maps${queryString(query)}`, { signal },
    ), lineupId),
  listPlayers: async (
    query: {
      search?: string;
      page?: number;
      page_size?: number;
      sort: 'player' | 'team' | 'matches' | 'kd' | 'kills' | 'deaths' | 'assists' | 'headshots' | 'adr' | 'damage' | 'last_match';
      direction: 'asc' | 'desc';
    },
    signal?: AbortSignal,
  ) => parsePlayerDirectoryPage(await request<PlayerDirectoryPage>(
    `/players${queryString({
      search: query.search,
      page: query.page,
      page_size: query.page_size,
      sort: query.sort,
      direction: query.direction,
    })}`,
    { signal },
  )),
  getPlayer: async (steamId: string, signal?: AbortSignal) => {
    const profile = parsePlayerProfile(await request<PlayerProfile>(
      `/players/${encodeURIComponent(steamId)}`,
      { signal },
    ));
    if (profile.player.steam_id !== steamId) {
      throw new Error('Player response does not match the requested exact player.');
    }
    return profile;
  },
  getPlayerReviewMetadata: async (
    steamId: string,
    signal?: AbortSignal,
  ): Promise<PlayerReviewMetadata> => parsePlayerReviewMetadata(
    await request<unknown>(`/players/${encodeURIComponent(steamId)}/metadata`, { signal }),
    steamId,
  ),
  updatePlayerReviewMetadata: async (
    steamId: string,
    update: ReviewMetadataUpdate,
    signal?: AbortSignal,
  ): Promise<PlayerReviewMetadata> => parsePlayerReviewMetadata(
    await request<unknown>(`/players/${encodeURIComponent(steamId)}/metadata`, {
      method: 'PUT',
      body: update,
      signal,
    }),
    steamId,
  ),
  getRoundReviewMetadata: async (
    demoId: string,
    round: number,
    signal?: AbortSignal,
  ): Promise<RoundReviewMetadata> => parseRoundReviewMetadata(
    await request<unknown>(`/demos/${encodeURIComponent(demoId)}/rounds/${round}/metadata`, { signal }),
    demoId,
    round,
  ),
  updateRoundReviewMetadata: async (
    demoId: string,
    round: number,
    update: ReviewMetadataUpdate,
    signal?: AbortSignal,
  ): Promise<RoundReviewMetadata> => parseRoundReviewMetadata(
    await request<unknown>(`/demos/${encodeURIComponent(demoId)}/rounds/${round}/metadata`, {
      method: 'PUT',
      body: update,
      signal,
    }),
    demoId,
    round,
  ),
  listPlayerMatches: async (
    steamId: string,
    query: { page: number; page_size: number },
    signal?: AbortSignal,
  ) => {
    const page = parsePlayerMatchPage(await request<PlayerMatchPage>(
      `/players/${encodeURIComponent(steamId)}/matches${queryString(query)}`,
      { signal },
    ));
    if (page.steam_id !== steamId) {
      throw new Error('Player match response does not match the requested exact player.');
    }
    return page;
  },
  listPlayerMaps: async (
    steamId: string,
    query: { page: number; page_size: number },
    signal?: AbortSignal,
  ) => {
    const page = parsePlayerMapPage(await request<PlayerMapPage>(
      `/players/${encodeURIComponent(steamId)}/maps${queryString(query)}`,
      { signal },
    ));
    if (page.steam_id !== steamId) {
      throw new Error('Player map response does not match the requested exact player.');
    }
    return page;
  },
  getPlayerHeatmap: async (
    steamId: string,
    query: { map: string; kind: 'all' | 'kills' | 'deaths' },
    signal?: AbortSignal,
  ) => {
    const heatmap = parsePlayerHeatmap(await request<PlayerHeatmap>(
      `/players/${encodeURIComponent(steamId)}/heatmap${queryString(query)}`,
      { signal },
    ));
    if (heatmap.steam_id !== steamId || heatmap.map_name !== query.map) {
      throw new Error('Player heatmap response does not match the requested exact map.');
    }
    return heatmap;
  },
  comparePlayers: async (left: string, right: string, signal?: AbortSignal) => {
    const comparison = parsePlayerComparison(await request<PlayerComparison>(
      `/players/compare${queryString({ left, right })}`,
      { signal },
    ));
    if (
      comparison.players[0].steam_id !== left
      || comparison.players[1].steam_id !== right
    ) {
      throw new Error('Player comparison does not match the requested exact players.');
    }
    return comparison;
  },
  avatarCacheStatus: (signal?: AbortSignal) =>
    request<AvatarCacheStatus>('/avatar-cache', { signal }),
  clearAvatarCache: (signal?: AbortSignal) =>
    request<AvatarCacheCleanup>('/avatar-cache', { method: 'DELETE', signal }),
  playbackStatus: (signal?: AbortSignal) =>
    request<DemoPlaybackStatus>('/playback/status', { signal }),
  preflightDemo: (
    id: string,
    options: DemoPlaybackOptions = {},
    signal?: AbortSignal,
  ) => request<DemoPlaybackPreflight>(
    `/demos/${encodeURIComponent(id)}/playback/preflight`,
    { method: 'POST', body: options, signal, timeoutMs: 120_000 },
  ),
  playDemo: (
    id: string,
    options: DemoPlaybackOptions = {},
  ) => request<DemoPlaybackLaunch>(
    `/demos/${encodeURIComponent(id)}/play`,
    { method: 'POST', body: options, timeoutMs: 600_000 },
  ),
  stopPlayback: () => request<DemoPlaybackStop>(
    '/playback/stop',
    { method: 'POST', body: {}, timeoutMs: 15_000 },
  ),
  startAnalysisRun: async (id: string, signal?: AbortSignal) =>
    parseAnalysisRun(await request<AnalysisRun>(`/demos/${encodeURIComponent(id)}/analysis-runs`, {
      method: 'POST',
      signal,
    })),
  getActiveAnalysisRun: async (id: string, signal?: AbortSignal) =>
    parseAnalysisRunDetail(await request<AnalysisRunDetail>(
      `/demos/${encodeURIComponent(id)}/analysis-runs/active`, { signal },
    )),
  getAnalysisRun: async (id: string, signal?: AbortSignal) => {
    const detail = parseAnalysisRunDetail(await request<AnalysisRunDetail>(
      `/analysis-runs/${encodeURIComponent(id)}`, { signal },
    ));
    if (detail.run.id !== id) {
      throw new Error('Analysis run response does not match the requested exact run.');
    }
    return detail;
  },
  cancelAnalysisRun: async (id: string, signal?: AbortSignal) => {
    const detail = parseAnalysisRunDetail(await request<AnalysisRunDetail>(
      `/analysis-runs/${encodeURIComponent(id)}/cancel`,
      { method: 'POST', signal, timeoutMs: null },
    ));
    if (detail.run.id !== id) {
      throw new Error('Analysis cancel response does not match the requested exact run.');
    }
    return detail;
  },
  getAnalysisRunResult: async (id: string, signal?: AbortSignal) => {
    const record = await request<MatchAnalysisRecord>(
      `/analysis-runs/${encodeURIComponent(id)}/result`, { signal },
    );
    return normalizeAnalysis(record);
  },
  getAnalysis: async (id: string, signal?: AbortSignal) => {
    const record = await request<MatchAnalysisRecord>(
      `/demos/${encodeURIComponent(id)}/analysis`,
      { signal },
    );
    return normalizeAnalysis(record);
  },
  reviewDemo: async (id: string, body: LlmReviewRequest, signal?: AbortSignal) => {
    const result = await request<LlmReviewResult>(`/demos/${encodeURIComponent(id)}/review`, {
      method: 'POST',
      body,
      signal,
      timeoutMs: 60_000,
    });
    return {
      ...result,
      evidence_ids: Array.isArray(result.evidence_ids)
        ? result.evidence_ids.filter((item): item is string => typeof item === 'string')
        : [],
      highlight_ids: Array.isArray(result.highlight_ids)
        ? result.highlight_ids.filter((item): item is string => typeof item === 'string')
        : [],
    };
  },
  inspectCosmetics: (id: string, signal?: AbortSignal) =>
    request<CosmeticInspectionReport>(`/demos/${encodeURIComponent(id)}/cosmetics`, {
      signal,
      timeoutMs: 120_000,
    }),
  getCosmeticCatalog: (signal?: AbortSignal) =>
    request<CosmeticCatalog>('/cosmetics/catalog', { signal, timeoutMs: 120_000 }),
  cosmeticImageUrl: (itemDefinitionIndex: number, paintKit: number) =>
    desktopMediaUrl(`/api/cosmetics/catalog/items/${itemDefinitionIndex}/paint-kits/${paintKit}/image`),
  listCosmeticPlans: (id: string, signal?: AbortSignal) =>
    request<CosmeticPlan[]>(`/demos/${encodeURIComponent(id)}/cosmetics/plans`, { signal }),
  createCosmeticPlan: (
    id: string,
    body: { name: string; patches: CosmeticRewriteRequest['patches'] },
  ) => request<CosmeticPlan>(`/demos/${encodeURIComponent(id)}/cosmetics/plans`, {
    method: 'POST',
    body,
  }),
  updateCosmeticPlan: (
    id: string,
    planId: string,
    body: { name: string; patches: CosmeticRewriteRequest['patches'] },
  ) => request<CosmeticPlan>(
    `/demos/${encodeURIComponent(id)}/cosmetics/plans/${encodeURIComponent(planId)}`,
    { method: 'PUT', body },
  ),
  deleteCosmeticPlan: (id: string, planId: string) => request<void>(
    `/demos/${encodeURIComponent(id)}/cosmetics/plans/${encodeURIComponent(planId)}`,
    { method: 'DELETE' },
  ),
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
  mapGeometryCache: (signal?: AbortSignal) => request<MapGeometryCacheSummary>('/source-assets/map-geometry', { signal, timeoutMs: null }),
  clearMapGeometryCache: () => request<void>('/source-assets/map-geometry', { method: 'DELETE', timeoutMs: null }),
  replayCacheStatus: (signal?: AbortSignal) =>
    request<ReplayCacheStatus>('/replay-cache', { signal }),
  clearReplayCache: () =>
    request<ReplayCacheCleanup>('/replay-cache', { method: 'DELETE' }),
  getHeatmap: (id: string, signal?: AbortSignal) =>
    request<HeatPointRecord[]>(`/demos/${encodeURIComponent(id)}/heatmap`, { signal }),
  getHudIcons: (signal?: AbortSignal) => request<Record<string, string>>('/source-assets/hud-icons', { signal }),
  getRadarOverview: (mapName: string, signal?: AbortSignal) =>
    request<RadarOverviewRecord>(
      `/maps/${encodeURIComponent(mapName)}/radar/metadata`,
      { signal },
    ),
};
