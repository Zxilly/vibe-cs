/**
 * Durable AgentSession queries and the renderer Adapter for the host-owned Agent turn.
 * The host persists requests, terminal replies and tool evidence before returning them.
 * This Module holds only the live projection and sends instruction/cancel intents.
 */

import {
  skipToken,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';

import type {
  AgentSessionEntryDraft,
  AgentSessionQuery,
  AgentSessionRetention,
  AgentWorkspaceSettings,
} from '../shared/desktop/dto';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';
import { resolveQueryTuning, type DataQueryTuning } from './queryTuning';

export {
  useAgentChatStream,
  type AgentChatSend,
  type AgentChatStream,
  type AgentChatStreamOptions,
  type AgentToolActivity,
} from './agentChatStream';

/* ── reads ───────────────────────────────────────────────────────────────── */

export function useAgentSessionList(query: AgentSessionQuery = {}, tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.sessions.list(query),
    queryFn: ({ signal }) => client.listAgentSessions(query, signal),
    ...resolveQueryTuning(tuning),
  });
}

export function useAgentSession(sessionId: string | null, tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.sessions.detail(sessionId ?? ''),
    queryFn:
      sessionId === null
        ? skipToken
        : ({ signal }: { signal: AbortSignal }) => client.getAgentSession(sessionId, signal),
    ...resolveQueryTuning(tuning, { enabled: sessionId !== null }),
  });
}

/** 设置 › AI 与 Agent › 会话: retention policy and the per-session take limit. */
export function useAgentWorkspaceSettings(tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.sessions.settings(),
    queryFn: ({ signal }) => client.getAgentWorkspaceSettings(signal),
    ...resolveQueryTuning(tuning),
  });
}

/** 「当前占用 38 MB · 14 条会话」. `plan_bytes` is what a clear will *not* free. */
export function useAgentSessionStorage(tuning: DataQueryTuning = {}) {
  const client = useDesktopClient();
  return useQuery({
    queryKey: qk.sessions.storage(),
    queryFn: ({ signal }) => client.getAgentSessionStorage(signal),
    ...resolveQueryTuning(tuning),
  });
}

/* ── writes ──────────────────────────────────────────────────────────────── */

export function useCreateAgentSession() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (title: string) => client.createAgentSession(title),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

export function useRenameAgentSession() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: { sessionId: string; title: string }) =>
      client.renameAgentSession(input.sessionId, input.title),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

export function useDeleteAgentSession() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (sessionId: string) => client.deleteAgentSession(sessionId),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

export function useAppendAgentSessionEntry() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (input: { sessionId: string; draft: AgentSessionEntryDraft }) =>
      client.appendAgentSessionEntry(input.sessionId, input.draft),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

export function useUpdateAgentWorkspaceSettings() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (settings: AgentWorkspaceSettings) =>
      client.updateAgentWorkspaceSettings(settings),
    onSuccess: (settings) => {
      queryClient.setQueryData(qk.sessions.settings(), settings);
      return queryClient.invalidateQueries({ queryKey: qk.sessions.storage() });
    },
  });
}

export function useExportAgentSessions() {
  const client = useDesktopClient();
  return useMutation({ mutationFn: () => client.exportAgentSessions() });
}

export function useClearAgentSessions() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => client.clearAgentSessions(),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

/** Applies the stored retention policy now, rather than at the next sweep. */
export function useApplyAgentSessionRetention() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => client.applyAgentSessionRetention(),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

/* ── invalidation ────────────────────────────────────────────────────────── */

export function invalidateSessions(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ queryKey: qk.sessions.all });
}

/** One session, for the rare write that provably touches nothing else. */
export function invalidateSession(client: QueryClient, sessionId: string): Promise<void> {
  return client.invalidateQueries({ queryKey: qk.sessions.detail(sessionId) });
}

/* ── helpers ─────────────────────────────────────────────────────────────── */

export function retentionOptionId(retention: AgentSessionRetention): string {
  switch (retention.mode) {
    case 'recent_count':
      return `recent_count:${String(retention.count)}`;
    case 'max_age_days':
      return `max_age_days:${String(retention.days)}`;
    default:
      return retention.mode;
  }
}
