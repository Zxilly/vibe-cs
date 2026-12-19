import type {
  ActivityFeed,
  ActivityItem,
  ActivityKind,
  ActivityQuery,
  AppConfig,
  CleanupMissingOutputsResult,
  CleanupStagedOutputsResult,
  DeleteOutputResult,
  DiagnosticExport,
  EditorMarker,
  ExportJobRecord,
  HlaeStatus,
  LlmTestResult,
  MatchDownloadJob,
  MatchHistoryItem,
  MatchHistorySyncResult,
  MediaAsset,
  MediaProxyCleanup,
  OutputKind,
  OutputPage,
  OutputQuery,
  Paginated,
  QuickCheckResponse,
  RecoveryScan,
  RuntimeState,
  StorageStatus,
  WaveformResponse,
} from '../dto';
import { queryString, request } from './transport';

export const mediaAndSystemCommands = {
  quickCheck: (signal?: AbortSignal) =>
    request<QuickCheckResponse>('/config/quick-check', { signal }),
  listActivities: (query: ActivityQuery = {}, signal?: AbortSignal) =>
    request<ActivityFeed>(
      `/activities${queryString({
        project_id: query.project_id,
        search: query.search?.trim(),
        kind: query.kind,
        state: query.state,
        page: query.page,
        page_size: query.page_size,
      })}`,
      { signal },
    ),
  getActivity: (kind: ActivityKind, id: string, signal?: AbortSignal) =>
    request<ActivityItem>(
      `/activities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`,
      { signal },
    ),
  dismissActivity: (kind: ActivityKind, id: string) =>
    request<void>(`/activities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  clearActivities: (state?: 'failed' | 'completed' | 'cancelled') =>
    request<{ cleared: number }>('/activities/clear', {
      method: 'POST',
      body: state === undefined ? {} : { state },
    }),
  runtimeState: (signal?: AbortSignal) => request<RuntimeState>('/app/runtime-state', { signal }),
  listMediaAssets: (projectId?: string, signal?: AbortSignal) =>
    request<{ items: MediaAsset[] }>(
      `/media/assets${queryString({ project_id: projectId })}`,
      { signal },
    ),
  getAssetWaveform: (id: string, buckets = 120, signal?: AbortSignal) =>
    request<WaveformResponse>(
      `/media/assets/${encodeURIComponent(id)}/waveform${queryString({ buckets })}`,
      { signal, timeoutMs: 90_000 },
    ),
  importMediaAsset: (
    path: string,
    options: { projectId?: string | undefined; name?: string | undefined; kind?: string | undefined } = {},
  ) =>
    request<MediaAsset>('/media/assets/import', {
      method: 'POST',
      body: {
        path,
        project_id: options.projectId ?? null,
        name: options.name ?? null,
        kind: options.kind ?? null,
      },
      timeoutMs: 90_000,
    }),
  deleteMediaAsset: (id: string) =>
    request<void>(`/media/assets/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  replaceMediaAssetMarkers: (id: string, markers: readonly EditorMarker[]) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/markers`, {
      method: 'PUT',
      body: { markers: [...markers] },
    }),
  relinkMediaAsset: (id: string, path: string) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/relink`, {
      method: 'POST',
      body: { path },
      timeoutMs: 90_000,
    }),
  generateMediaProxy: (id: string) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/proxy`, {
      method: 'POST',
      body: {},
      timeoutMs: 20 * 60_000,
    }),
  cleanupMediaProxies: () =>
    request<MediaProxyCleanup>('/media/proxies/cleanup', {
      method: 'POST',
      body: {},
      timeoutMs: 120_000,
    }),
  getExportJob: (id: string, signal?: AbortSignal) =>
    request<ExportJobRecord>(`/exports/${encodeURIComponent(id)}`, { signal }),
  cancelExportJob: (id: string) =>
    request<ExportJobRecord>(`/exports/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      body: {},
    }),
  listOutputs: (query: OutputQuery = {}, signal?: AbortSignal) =>
    request<OutputPage>(
      `/outputs${queryString({
        project_id: query.project_id,
        page: query.page,
        page_size: query.page_size,
        kind: query.kind,
        status: query.status,
        availability: query.availability,
        search: query.search,
      })}`,
      { signal },
    ),
  deleteOutput: (kind: OutputKind, id: string, deleteFile = false) =>
    request<DeleteOutputResult>(
      `/outputs/${kind}/${encodeURIComponent(id)}?delete_file=${String(deleteFile)}`,
      { method: 'DELETE' },
    ),
  cleanupMissingOutputs: (kind?: OutputKind) =>
    request<CleanupMissingOutputsResult>('/outputs/cleanup-missing', {
      method: 'POST',
      body: kind ? { kind } : {},
    }),
  cleanupStagedOutputs: () =>
    request<CleanupStagedOutputsResult>('/outputs/cleanup-staged', {
      method: 'POST',
      body: {},
    }),
  scanRecoveryOutputs: (signal?: AbortSignal) =>
    request<RecoveryScan>('/outputs/recovery-scan', { signal }),
  getConfig: (signal?: AbortSignal) => request<AppConfig>('/config', { signal }),
  getHlaeStatus: (signal?: AbortSignal) => request<HlaeStatus>('/hlae/status', { signal }),
  storageStatus: (signal?: AbortSignal) => request<StorageStatus>('/storage/status', { signal }),
  updateConfig: (config: AppConfig) =>
    request<AppConfig>('/config', { method: 'PUT', body: config }),
  testLlm: (llm: AppConfig['llm']) =>
    request<LlmTestResult>('/llm/test', { method: 'POST', body: llm, timeoutMs: 60_000 }),
  listMatchHistory: (page = 1, pageSize = 50, signal?: AbortSignal, search?: string) =>
    request<Paginated<MatchHistoryItem>>(
      `/match-history/matches${queryString({ page, page_size: pageSize, search: search?.trim() })}`,
      { signal },
    ),
  syncMatchHistory: () =>
    request<MatchHistorySyncResult>('/match-history/sync', {
      method: 'POST',
      body: {},
      timeoutMs: 120_000,
    }),
  downloadMatchDemo: (matchId: string) =>
    request<MatchDownloadJob>(
      '/match-history/download',
      { method: 'POST', body: { match_id: matchId }, timeoutMs: 120_000 },
    ),
  listActiveMatchDownloadJobs: (signal?: AbortSignal) =>
    request<MatchDownloadJob[]>('/match-history/downloads/active', { signal }),
  cancelMatchDownload: (jobId: string) =>
    request<MatchDownloadJob>(`/match-history/download/${encodeURIComponent(jobId)}`, {
      method: 'DELETE',
    }),
  exportDiagnostics: () =>
    request<DiagnosticExport>('/app/diagnostics/export', { method: 'POST', body: {} }),
};
