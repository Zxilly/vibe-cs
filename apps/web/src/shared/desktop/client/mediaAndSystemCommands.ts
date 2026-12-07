import { parseActivityFeed, parseActivityItem } from '../activityContract';
import type {
  ActivityKind,
  ActivityQuery,
  AppConfig,
  BatchDeleteOutputResult,
  CleanupMissingOutputsResult,
  CleanupStagedOutputsResult,
  DeleteOutputResult,
  DetectedPaths,
  EditorMarker,
  ExportJobRecord,
  HlaeStatus,
  LlmTestResult,
  MatchDownloadJob,
  MatchHistoryItem,
  MatchHistorySyncResult,
  MediaAsset,
  MediaProxyCleanup,
  OutputItem,
  OutputKind,
  OutputPage,
  OutputQuery,
  OutputReference,
  Paginated,
  QuickCheckResponse,
  RecordedClipRecord,
  RecoveryScan,
  RecoveryStatus,
  RuntimeState,
  StorageStatus,
  WaveformResponse,
} from '../dto';
import type { DiagnosticExport } from '../product';
import type { ActivityFeed, ActivityItem } from '../viewModels';
import { configUpdatePayload, normalizeRecordedClip } from './normalizers';
import { queryString, request, uploadNativeFile } from './transport';

export const mediaAndSystemCommands = {
  quickCheck: (signal?: AbortSignal) =>
    request<QuickCheckResponse>('/config/quick-check', { signal }),
  listActivities: async (query: ActivityQuery = {}, signal?: AbortSignal) =>
    parseActivityFeed(await request<ActivityFeed>(
      `/activities${queryString({
        project_id: query.project_id,
        search: query.search?.trim(),
        kind: query.kind,
        state: query.state,
        page: query.page,
        page_size: query.page_size,
      })}`,
      { signal },
    )),
  getActivity: async (kind: ActivityKind, id: string, signal?: AbortSignal) => {
    const item = parseActivityItem(await request<ActivityItem>(
      `/activities/${encodeURIComponent(kind)}/${encodeURIComponent(id)}`,
      { signal },
    ));
    if (item.kind !== kind || item.job_id !== id || item.id !== `${kind}:${id}`) {
      throw new Error('Activity response does not match the requested exact locator.');
    }
    return item;
  },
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
  listRecordedClips: async (signal?: AbortSignal) => {
    const page = await request<Paginated<RecordedClipRecord>>('/recorded-clips', { signal });
    return { ...page, items: page.items.map(normalizeRecordedClip) };
  },
  listRecordedClipRecords: (signal?: AbortSignal) =>
    request<Paginated<RecordedClipRecord>>('/recorded-clips?page=1&page_size=200', { signal }),
  /**
   * Returns the unreduced wire record rather than the `RecordedClip` shape
   * `listRecordedClips` normalizes to: an inspector that just edited the title
   * needs `path`, `tags` and `metadata` back, and those are exactly what the
   * normalization drops.
   */
  patchRecordedClip: (
    id: string,
    patch: Partial<Pick<RecordedClipRecord, 'title' | 'player_name' | 'category' | 'tags' | 'metadata'>>,
  ) =>
    request<RecordedClipRecord>(`/recorded-clips/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: patch,
    }),
  deleteRecordedClip: (id: string) =>
    request<void>(`/recorded-clips/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listMediaAssets: (projectId?: string, signal?: AbortSignal) =>
    request<{ items: MediaAsset[] }>(
      `/media/assets${queryString({ project_id: projectId })}`,
      { signal },
    ),
  uploadMediaAssets: async (files: File[], projectId?: string) => {
    const results = await Promise.all(
      files.map((file) => uploadNativeFile<{ items: MediaAsset[] }>('/media/assets', file, projectId)),
    );
    return { items: results.flatMap((result) => result.items) };
  },
  getAssetWaveform: (id: string, buckets = 120, signal?: AbortSignal) =>
    request<WaveformResponse>(
      `/media/assets/${encodeURIComponent(id)}/waveform${queryString({ buckets })}`,
      { signal, timeoutMs: 90_000 },
    ),
  getMediaAsset: (id: string, signal?: AbortSignal) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}`, { signal }),
  /**
   * Registers a file already on disk as a managed asset, without copying it
   * through the upload path. Every field of the body is required by the route
   * even when it is `null`, so all four are always sent.
   */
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
  /** Renders the asset's audio stream into a second, managed audio asset. */
  extractAssetAudio: (id: string) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/extract-audio`, {
      method: 'POST',
      body: {},
      timeoutMs: 20 * 60_000,
    }),
  relinkMediaAsset: (id: string, path: string) =>
    request<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/relink`, {
      method: 'POST',
      body: { path },
      timeoutMs: 90_000,
    }),
  replaceMediaAsset: (id: string, file: File) =>
    uploadNativeFile<MediaAsset>(`/media/assets/${encodeURIComponent(id)}/replace`, file),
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
  getRecordedClipWaveform: (id: string, buckets = 120, signal?: AbortSignal) =>
    request<WaveformResponse>(
      `/recorded-clips/${encodeURIComponent(id)}/waveform${queryString({ buckets })}`,
      { signal, timeoutMs: 90_000 },
    ),
  listExportJobs: (projectId?: string, signal?: AbortSignal) =>
    request<{ items: ExportJobRecord[] }>(
      `/exports${queryString({ project_id: projectId })}`,
      { signal },
    ),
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
  renameOutput: (kind: OutputKind, id: string, fileName: string) =>
    request<OutputItem>(`/outputs/${kind}/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      body: { file_name: fileName },
    }),
  deleteOutput: (kind: OutputKind, id: string, deleteFile = false) =>
    request<DeleteOutputResult>(
      `/outputs/${kind}/${encodeURIComponent(id)}?delete_file=${String(deleteFile)}`,
      { method: 'DELETE' },
    ),
  batchDeleteOutputs: (items: OutputReference[], deleteFiles = false) =>
    request<BatchDeleteOutputResult>('/outputs/batch-delete', {
      method: 'POST',
      body: { items, delete_files: deleteFiles },
    }),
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
  detectPaths: () => request<DetectedPaths>('/config/detect-paths', { method: 'POST', body: {} }),
  getHlaeStatus: (signal?: AbortSignal) => request<HlaeStatus>('/hlae/status', { signal }),
  storageStatus: (signal?: AbortSignal) => request<StorageStatus>('/storage/status', { signal }),
  updateConfig: (config: AppConfig) =>
    request<AppConfig>('/config', { method: 'PUT', body: configUpdatePayload(config) }),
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
  testMatchHistory: (steam: AppConfig['steam']) =>
    request<unknown>('/match-history/test', {
      method: 'POST',
      body: steam,
    }),
  downloadMatchDemo: (matchId: string) =>
    request<MatchDownloadJob>(
      '/match-history/download',
      { method: 'POST', body: { match_id: matchId }, timeoutMs: 120_000 },
    ),
  listActiveMatchDownloadJobs: (signal?: AbortSignal) =>
    request<MatchDownloadJob[]>('/match-history/downloads/active', { signal }),
  getMatchDownloadJob: (jobId: string, signal?: AbortSignal) =>
    request<MatchDownloadJob>(`/match-history/download/${encodeURIComponent(jobId)}`, { signal }),
  cancelMatchDownload: (jobId: string) =>
    request<MatchDownloadJob>(`/match-history/download/${encodeURIComponent(jobId)}`, {
      method: 'DELETE',
    }),
  disconnectMatchHistory: () =>
    request<{ disconnected: boolean }>('/match-history/credentials', { method: 'DELETE' }),
  recoveryStatus: (signal?: AbortSignal) =>
    request<RecoveryStatus>('/config-backup/status', { signal }),
  recoverConfiguration: () =>
    request<RecoveryStatus>('/config-backup/restore', { method: 'POST', body: {} }),
  /** Writes a diagnostic report under the data directory and answers its path. */
  exportDiagnostics: () =>
    request<DiagnosticExport>('/app/diagnostics/export', { method: 'POST', body: {} }),
};
