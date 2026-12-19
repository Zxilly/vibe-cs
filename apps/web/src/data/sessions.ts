/**
 * Durable AgentSession queries and the renderer Adapter for the host-owned Agent turn.
 * The host persists requests, terminal replies and tool evidence before returning them.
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

export function useCreateAgentSession() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (title: string) => client.createAgentSession(title),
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

export function useClearAgentSessions() {
  const client = useDesktopClient();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => client.clearAgentSessions(),
    onSuccess: () => invalidateSessions(queryClient),
  });
}

export function invalidateSessions(client: QueryClient): Promise<void> {
  return client.invalidateQueries({ queryKey: qk.sessions.all });
}
