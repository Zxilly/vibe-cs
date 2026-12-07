import { t } from '@lingui/core/macro';
import { useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useRef, useState } from 'react';

import type {
  AgentChatInput,
  AgentEvent,
  AgentSession,
  AgentSessionEntry,
  AgentToolCall,
  AgentToolCallStarted,
  AgentToolCallStatus,
  JsonValue,
} from '../shared/desktop/dto';
import { useDesktopClient } from './desktopClient';
import { qk } from './keys';

/** What the composer hands `send`. Everything but the text is context. */
export interface AgentChatSend {
  readonly message: string;
  /** Overrides the selected session for the first atomic create-and-send action. */
  readonly sessionId?: string | undefined;
  /** Failed/cancelled assistant entry this new turn retries. */
  readonly retryOf?: string | null | undefined;
  readonly projectId: string;
  readonly workspaceContext?: Partial<AgentChatInput['workspaceContext']>;
}

export interface AgentChatStream {
  /** `true` from the moment `send` is called until complete / error / cancel. */
  readonly streaming: boolean;
  /** The assistant text accumulated so far. Never written to the cache. */
  readonly draft: string;
  /** The service's message when the stream failed, for an in-place Notice. */
  readonly error: string | null;
  /** Completed structured tool calls from the in-flight turn, in execution order. */
  readonly activity?: readonly AgentToolActivity[] | undefined;
  send: (input: AgentChatSend) => Promise<void>;
  cancel: () => void;
}

export interface AgentToolActivity {
  readonly id: string;
  readonly name: string;
  readonly input: JsonValue;
  readonly output: JsonValue | null;
  readonly status: AgentToolCallStatus | 'running';
}

export interface AgentChatStreamOptions {
  /** The durable session to continue. `null` disables `send`. */
  readonly sessionId: string | null;
}

/** One live projection of a Desktop-owned Agent turn. */
export function useAgentChatStream(options: AgentChatStreamOptions): AgentChatStream {
  const client = useDesktopClient();
  const queryClient = useQueryClient();
  const [streaming, setStreaming] = useState(false);
  const [draft, setDraft] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [activity, setActivity] = useState<readonly AgentToolActivity[]>([]);
  const requestIdRef = useRef<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      const requestId = requestIdRef.current;
      requestIdRef.current = null;
      if (requestId !== null) {
        void client.cancelAgentChat(requestId).catch((cause: unknown) => {
          console.error('Unable to stop the Agent while leaving the workspace', cause);
        });
      }
    };
  }, [client]);

  const cancel = useCallback(() => {
    const requestId = requestIdRef.current;
    if (requestId === null) return;
    void client.cancelAgentChat(requestId).catch((cause: unknown) => {
      if (mountedRef.current && requestIdRef.current === requestId) {
        const detail = messageOf(cause);
        setError(t`停止 Agent 时发生错误：${detail}`);
      }
    });
  }, [client]);

  const sessionId = options.sessionId;
  const send = useCallback(async (input: AgentChatSend) => {
    const targetSessionId = input.sessionId ?? sessionId;
    if (targetSessionId === null || requestIdRef.current !== null) return;
    const requestId = createRequestId();
    requestIdRef.current = requestId;
    setStreaming(true);
    setDraft('');
    setError(null);
    setActivity([]);
    let text = '';
    try {
      const result = await client.streamAgentChat(buildChatInput(requestId, targetSessionId, input), (event: AgentEvent) => {
        if (requestIdRef.current !== requestId) return;
        switch (event.type) {
          case 'started':
            void queryClient.invalidateQueries({ queryKey: qk.sessions.all });
            break;
          case 'textDelta':
            text += event.delta;
            if (mountedRef.current) setDraft(text);
            break;
          case 'toolCallStarted':
            if (mountedRef.current) setActivity((current) => upsertToolActivity(current, runningToolActivity(event.toolCall)));
            break;
          case 'toolCallFinished':
            if (mountedRef.current) setActivity((current) => upsertToolActivity(current, event.toolCall));
            if (event.toolCall.status === 'completed' && projectMutatingTool(event.toolCall.name)) {
              void invalidateAgentProject(queryClient, input.projectId);
            }
            break;
          case 'complete':
            cacheAgentTurn(queryClient, targetSessionId, event.turn);
            break;
        }
      });
      cacheAgentTurn(queryClient, result.sessionId, result.turn);
      if (requestIdRef.current === requestId && mountedRef.current) {
        setError(result.turn.kind === 'assistant' ? result.turn.error : null);
        setDraft('');
      }
    } catch (cause) {
      if (requestIdRef.current === requestId && mountedRef.current) {
        const detail = messageOf(cause);
        setError(t`对话保存失败，请重试。${detail}`);
      }
      throw cause;
    } finally {
      if (requestIdRef.current === requestId) {
        requestIdRef.current = null;
        if (mountedRef.current) {
          setStreaming(false);
          setActivity([]);
        }
      }
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: qk.sessions.all }),
        invalidateAgentProject(queryClient, input.projectId),
      ]);
    }
  }, [client, queryClient, sessionId]);

  return { streaming, draft, error, activity, send, cancel };
}

function runningToolActivity(call: AgentToolCallStarted): AgentToolActivity {
  return { ...call, output: null, status: 'running' };
}

function upsertToolActivity(
  activity: readonly AgentToolActivity[],
  call: AgentToolActivity | AgentToolCall,
): AgentToolActivity[] {
  const next = [...activity];
  const index = next.findIndex((candidate) => candidate.id === call.id);
  if (index < 0) next.push(call);
  else next[index] = call;
  return next;
}

function projectMutatingTool(name: string): boolean {
  return name === 'apply_project_patch' || name === 'replace_story_timeline';
}

function invalidateAgentProject(queryClient: QueryClient, projectId: string): Promise<void> {
  return Promise.all([
    queryClient.invalidateQueries({ queryKey: qk.projects.detail(projectId) }),
    queryClient.invalidateQueries({ queryKey: qk.projects.changeGroups(projectId) }),
    queryClient.invalidateQueries({ queryKey: qk.projects.editLease(projectId) }),
  ]).then(() => undefined);
}

function cacheAgentTurn(
  queryClient: QueryClient,
  sessionId: string,
  turn: AgentSessionEntry,
): void {
  queryClient.setQueryData<AgentSession>(qk.sessions.detail(sessionId), (session) => {
    if (session === undefined) return session;
    const index = session.entries.findIndex((entry) => entry.id === turn.id);
    const entries = [...session.entries];
    if (index < 0) entries.push(turn);
    else entries[index] = turn;
    return { ...session, updated_at: turn.at, entries };
  });
}

function buildChatInput(
  requestId: string,
  sessionId: string,
  input: AgentChatSend,
): AgentChatInput {
  const context = input.workspaceContext ?? {};
  return {
    requestId,
    sessionId,
    projectId: input.projectId,
    retryOf: input.retryOf ?? null,
    workspaceContext: {
      projectId: context.projectId ?? input.projectId,
      lens: context.lens ?? 'quick',
      selectedClipId: context.selectedClipId ?? null,
      selectedClipIds: context.selectedClipIds ?? [],
      targetTrackId: context.targetTrackId ?? null,
      targetTrackIds: context.targetTrackIds ?? [],
      playheadSeconds: context.playheadSeconds ?? null,
      rangeInSeconds: context.rangeInSeconds ?? null,
      rangeOutSeconds: context.rangeOutSeconds ?? null,
    },
    message: input.message,
  };
}

function createRequestId(): string {
  if (typeof globalThis.crypto?.randomUUID === 'function') return globalThis.crypto.randomUUID();
  const hex = (length: number): string =>
    Array.from({ length }, () => Math.floor(Math.random() * 16).toString(16)).join('');
  return `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;
}

function messageOf(cause: unknown): string {
  if (cause instanceof Error && cause.message !== '') return cause.message;
  return String(cause);
}
