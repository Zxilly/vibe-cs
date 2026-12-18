import { Channel, invoke } from '@tauri-apps/api/core';

import { t } from '@lingui/core/macro';
import type {
  AgentChatInput,
  AgentChatResult,
  AgentEvent,
  AgentSession,
  AgentSessionEntry,
  AgentSessionEntryDraft,
  AgentSessionExport,
  AgentSessionPage,
  AgentSessionPurge,
  AgentSessionQuery,
  AgentSessionStorageStats,
  AgentStatus,
  AgentWorkspaceSettings,
  AudioAnalysis,
  AudioAnalysisOptions,
  BeatAlignmentDraft,
  BeatAlignmentRequest,
  CreateMulticamRequest,
  CreateNestedSequenceRequest,
  CreateNestedSequenceResponse,
  CreateProjectRequest,
  ExportJobRecord,
  MulticamEditResponse,
  NestedSequenceMedia,
  PendingExportChain,
  Project,
  ProjectCameraPreviewResponse,
  ProjectChangeGroup,
  ProjectDeliveryGate,
  ProjectEditLease,
  ProjectPatch,
  ProjectPatchResult,
  ProjectRenderPreviewCleanup,
  RecordingExecutionResponse,
  RecordingJob,
  RecordingPlanResponse,
  RefreshNestedSequenceResponse,
} from '../dto';
import { DEFAULT_AUDIO_ANALYSIS_OPTIONS } from './normalizers';
import {
  DesktopError,
  REPLAY_PREPARATION_TIMEOUT_MS,
  commandFailure,
  isDesktopCommandFailure,
  queryString,
  request,
} from './transport';

export const projectCommands = {
  agentStatus: () => invoke<AgentStatus>('agent_status'),
  cancelAgentChat: (requestId: string) => invoke<boolean>('agent_cancel', { requestId }),
  streamAgentChat: async (input: AgentChatInput, onEvent: (event: AgentEvent) => void) => {
    const channel = new Channel<AgentEvent>();
    // oxlint-disable-next-line unicorn/prefer-add-event-listener -- a Tauri Channel is not an EventTarget
    channel.onmessage = onEvent;
    try {
      return await invoke<AgentChatResult>('agent_chat', { input, onEvent: channel });
    } catch (error) {
      if (isDesktopCommandFailure(error)) throw commandFailure(error);
      throw new DesktopError(t`无法连接到本地服务，请确认服务正在运行。`, 0, 'AGENT_COMMAND_FAILED');
    }
  },
  // --- Agent session layer (spec §4.6). Plain routes under the one desktop_call. ---
  /** Session drawer list and search over session title, Demo and player. */
  listAgentSessions: (query: AgentSessionQuery = {}, signal?: AbortSignal) =>
    request<AgentSessionPage>(
      `/agent/sessions${queryString({ q: query.q ?? undefined, limit: query.limit ?? undefined })}`,
      { signal },
    ),
  createAgentSession: (title: string) =>
    request<AgentSession>('/agent/sessions', { method: 'POST', body: { title } }),
  getAgentSession: (sessionId: string, signal?: AbortSignal) =>
    request<AgentSession>(`/agent/sessions/${encodeURIComponent(sessionId)}`, { signal }),
  renameAgentSession: (sessionId: string, title: string) =>
    request<AgentSession>(`/agent/sessions/${encodeURIComponent(sessionId)}`, {
      method: 'PATCH', body: { title },
    }),
  /** Removes the conversation only; referenced plans, tasks and outputs stay. */
  deleteAgentSession: (sessionId: string) =>
    request<void>(`/agent/sessions/${encodeURIComponent(sessionId)}`, { method: 'DELETE' }),
  appendAgentSessionEntry: (sessionId: string, draft: AgentSessionEntryDraft) =>
    request<AgentSessionEntry>(`/agent/sessions/${encodeURIComponent(sessionId)}/entries`, {
      method: 'POST', body: draft,
    }),
  listProjects: (signal?: AbortSignal) => request<Project[]>('/projects', { signal }),
  getProject: (projectId: string, signal?: AbortSignal) =>
    request<Project>(`/projects/${encodeURIComponent(projectId)}`, { signal }),
  getProjectCameraPreview: (projectId: string, clipId: string, revision: number, signal?: AbortSignal) =>
    request<ProjectCameraPreviewResponse>(`/projects/${encodeURIComponent(projectId)}/clips/${encodeURIComponent(clipId)}/camera-preview`, {
      method: 'POST', body: { revision }, signal, timeoutMs: REPLAY_PREPARATION_TIMEOUT_MS,
    }),
  getProjectDeliveryGate: (projectId: string, signal?: AbortSignal) =>
    request<ProjectDeliveryGate>(`/projects/${encodeURIComponent(projectId)}/delivery-gate`, { signal }),
  createProject: (requestBody: CreateProjectRequest) =>
    request<Project>('/projects', { method: 'POST', body: requestBody }),
  deleteProject: (projectId: string) =>
    request<void>(`/projects/${encodeURIComponent(projectId)}`, { method: 'DELETE' }),
  createProjectRecordingPlan: (projectId: string, expectedRevision: number, clipIds: string[] = []) =>
    request<RecordingPlanResponse>(
      `/projects/${encodeURIComponent(projectId)}/recording-plan`,
      { method: 'POST', body: { expected_revision: expectedRevision, clip_ids: clipIds }, timeoutMs: null },
    ),
  exportProject: (
    projectId: string,
    options: { expected_revision: number; encoder: string; quality: number; range_start_seconds?: number | null; range_end_seconds?: number | null },
  ) => request<{ job_id: string; status: string }>(
    `/projects/${encodeURIComponent(projectId)}/export`,
    { method: 'POST', body: { confirm: true, ...options }, timeoutMs: null },
  ),
  listProjectRenderPreviews: (projectId: string, signal?: AbortSignal) =>
    request<ExportJobRecord[]>(
      `/projects/${encodeURIComponent(projectId)}/render-previews`,
      { signal },
    ),
  renderProjectPreview: (
    projectId: string,
    options: { encoder: string; quality: number; range_start_seconds: number; range_end_seconds: number },
  ) => request<{ job_id: string; status: string }>(
    `/projects/${encodeURIComponent(projectId)}/render-previews`,
    { method: 'POST', body: options, timeoutMs: null },
  ),
  clearProjectRenderPreviews: (projectId: string) =>
    request<ProjectRenderPreviewCleanup>(
      `/projects/${encodeURIComponent(projectId)}/render-previews`,
      { method: 'DELETE', timeoutMs: null },
    ),
  listNestedSequenceMedia: (projectId: string, signal?: AbortSignal) =>
    request<NestedSequenceMedia[]>(
      `/projects/${encodeURIComponent(projectId)}/nested-sequences`,
      { signal },
    ),
  createNestedSequence: (projectId: string, body: CreateNestedSequenceRequest) =>
    request<CreateNestedSequenceResponse>(
      `/projects/${encodeURIComponent(projectId)}/nested-sequences`,
      { method: 'POST', body, timeoutMs: null },
    ),
  refreshNestedSequence: (projectId: string, clipId: string, baseRevision: number) =>
    request<RefreshNestedSequenceResponse>(
      `/projects/${encodeURIComponent(projectId)}/nested-sequences/${encodeURIComponent(clipId)}/refresh`,
      { method: 'POST', body: { base_revision: baseRevision }, timeoutMs: null },
    ),
  createMulticam: (projectId: string, body: CreateMulticamRequest) =>
    request<MulticamEditResponse>(
      `/projects/${encodeURIComponent(projectId)}/multicam`,
      { method: 'POST', body, timeoutMs: null },
    ),
  switchMulticamAngle: (
    projectId: string,
    body: { base_revision: number; group_id: string; angle: number; timeline_time: number },
  ) => request<MulticamEditResponse>(
    `/projects/${encodeURIComponent(projectId)}/multicam/switch`,
    { method: 'POST', body, timeoutMs: null },
  ),
  applyProjectPatch: (patch: ProjectPatch) =>
    request<ProjectPatchResult>(`/projects/${encodeURIComponent(patch.project_id)}`, {
      method: 'PATCH', body: patch,
    }),
  listProjectChangeGroups: (projectId: string, signal?: AbortSignal) =>
    request<ProjectChangeGroup[]>(
      `/projects/${encodeURIComponent(projectId)}/change-groups`,
      { signal },
    ),
  revertProjectChangeGroup: (projectId: string, changeGroupId: string, expectedRevision: number) =>
    request<ProjectPatchResult>(
      `/projects/${encodeURIComponent(projectId)}/change-groups/${encodeURIComponent(changeGroupId)}/revert`,
      { method: 'POST', body: { expected_revision: expectedRevision } },
    ),
  getProjectEditLease: (projectId: string, signal?: AbortSignal) =>
    request<ProjectEditLease | null>(
      `/projects/${encodeURIComponent(projectId)}/edit-lease`,
      { signal },
    ),
  getAgentWorkspaceSettings: (signal?: AbortSignal) =>
    request<AgentWorkspaceSettings>('/agent/workspace/settings', { signal }),
  updateAgentWorkspaceSettings: (settings: AgentWorkspaceSettings) =>
    request<AgentWorkspaceSettings>('/agent/workspace/settings', { method: 'PUT', body: settings }),
  getAgentSessionStorage: (signal?: AbortSignal) =>
    request<AgentSessionStorageStats>('/agent/workspace/storage', { signal }),
  exportAgentSessions: () =>
    request<AgentSessionExport>('/agent/workspace/storage/export', { timeoutMs: 60_000 }),
  clearAgentSessions: () =>
    request<AgentSessionPurge>('/agent/workspace/storage', { method: 'DELETE', timeoutMs: null }),
  applyAgentSessionRetention: () =>
    request<AgentSessionPurge>('/agent/workspace/storage/retention', {
      method: 'POST', timeoutMs: null,
    }),
  analyzeAudioAsset: (assetId: string, options?: AudioAnalysisOptions) =>
    request<AudioAnalysis>(`/media/assets/${encodeURIComponent(assetId)}/audio-analysis${queryString(options ?? DEFAULT_AUDIO_ANALYSIS_OPTIONS)}`),
  alignClipsToBeats: (body: BeatAlignmentRequest) =>
    request<BeatAlignmentDraft>('/media/audio/align-clips', { method: 'POST', body }),
  executeRecordingPlan: (
    projectId: string,
    planId: string,
    options?: {
      readonly auto_export?: {
        readonly expected_revision: number;
        readonly encoder: string;
        readonly quality: number;
        readonly range_start_seconds?: number | null;
        readonly range_end_seconds?: number | null;
      };
    },
  ) =>
    request<RecordingExecutionResponse>(
      `/projects/${encodeURIComponent(projectId)}/recording-plans/${encodeURIComponent(planId)}/execute`,
      {
        method: 'POST',
        body: {
          offline_insecure_acknowledged: true,
          ...(options?.auto_export === undefined
            ? {}
            : { auto_export: { confirm: true, ...options.auto_export } }),
        },
        timeoutMs: null,
      },
    ),
  listProjectExportChains: (projectId: string, signal?: AbortSignal) =>
    request<PendingExportChain[]>(
      `/projects/${encodeURIComponent(projectId)}/export-chains`,
      { signal },
    ),
  cancelProjectExportChain: (projectId: string, recordingJobId: string) =>
    request<PendingExportChain>(
      `/projects/${encodeURIComponent(projectId)}/export-chains/${encodeURIComponent(recordingJobId)}`,
      { method: 'DELETE' },
    ),
  getRecordingJob: (id: string, signal?: AbortSignal) =>
    request<RecordingJob>(`/recording/jobs/${encodeURIComponent(id)}`, { signal }),
  cancelRecordingJob: (id: string) =>
    request<RecordingJob>(`/recording/jobs/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      body: {},
    }),
  abortRecording: () => request<void>('/recording/abort', { method: 'POST', body: {} }),
};
