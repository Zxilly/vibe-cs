import { fireEvent, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type {
  AgentChatInput,
  AgentEvent,
  AgentSession,
  AgentSessionEntryDraft,
} from '../../shared/desktop/dto';
import { renderPage } from '../../test/renderPage';
import { resetAgentStore, useAgentStore } from './agentStore';
import { GlobalAgentDrawer } from './GlobalAgentDrawer';
import { HomeAgentCreatorCard } from './HomeAgentCreatorCard';

const SESSION_ID = '00000000-0000-4000-8000-000000000201';
const CREATED_PROJECT_ID = '00000000-0000-4000-8000-000000000301';
const DEMO_ID = '00000000-0000-4000-8000-000000000401';

function GlobalAgentTestHarness({
  initialPath = '/',
  onNavigate,
}: {
  readonly initialPath?: string;
  readonly onNavigate: (to: string) => void;
}) {
  const drawerOpen = useAgentStore((state) => state.drawerOpen);
  const closeAgentDrawer = useAgentStore((state) => state.closeAgentDrawer);
  const [pathname] = useState(initialPath);
  return (
    <div>
      <HomeAgentCreatorCard />
      <GlobalAgentDrawer
        open={drawerOpen}
        onClose={closeAgentDrawer}
        pathname={pathname}
        search=""
        onNavigate={onNavigate}
      />
    </div>
  );
}

describe('app-wide first-class Agent Co-Pilot and Home Creator', () => {
  beforeEach(() => {
    globalThis.localStorage.clear();
    resetAgentStore();
  });

  it('launches an app-level Agent turn from HomeAgentCreatorCard with projectId=null and hands off to the created Project with session continuity', async () => {
    const onNavigate = vi.fn();
    let storedSession: AgentSession = {
      id: SESSION_ID,
      title: '挑最近一场比赛自动剪成高光作品',
      created_at: '2026-09-01T10:00:00Z',
      updated_at: '2026-09-01T10:00:00Z',
      entries: [],
    };
    const createAgentSession = vi.fn(async (title: string) => {
      storedSession = { ...storedSession, title };
      return storedSession;
    });
    const streamAgentChat = vi.fn(async (
      input: AgentChatInput,
      onEvent: (event: AgentEvent) => void,
    ) => {
      const createCall = {
        id: `${input.requestId}:tool:1`,
        name: 'manage_projects',
        input: { action: 'create_project', name: 'Mirage 集锦' },
        output: { id: CREATED_PROJECT_ID, name: 'Mirage 集锦' },
        status: 'completed' as const,
      };
      const navCall = {
        id: `${input.requestId}:tool:2`,
        name: 'control_workspace_ui',
        input: { action: 'navigate', route: `/projects/${CREATED_PROJECT_ID}` },
        output: {
          status: 'ui_command_emitted',
          uiCommand: { action: 'navigate', route: `/projects/${CREATED_PROJECT_ID}` },
        },
        status: 'completed' as const,
      };
      onEvent({ type: 'started', sessionId: SESSION_ID });
      onEvent({
        type: 'toolCallStarted',
        toolCall: { id: createCall.id, name: createCall.name, input: createCall.input },
      });
      onEvent({
        type: 'toolCallFinished',
        toolCall: createCall,
      });
      onEvent({
        type: 'toolCallFinished',
        toolCall: navCall,
      });
      onEvent({ type: 'textDelta', delta: '已创建并编排好高光时间线。' });
      const turn = {
        kind: 'assistant' as const,
        id: 'turn-1',
        at: '2026-09-01T10:00:05Z',
        request_id: input.requestId,
        retry_of: null,
        content: '已创建并编排好高光时间线。',
        status: 'completed' as const,
        tool_calls: [createCall, navCall],
        error: null,
        metadata: null,
      };
      storedSession = {
        ...storedSession,
        entries: [
          { kind: 'user', id: 'u-1', at: '2026-09-01T10:00:01Z', content: input.message },
          turn,
        ],
      };
      onEvent({ type: 'complete', turn });
      return { sessionId: SESSION_ID, turn };
    });

    renderPage({
      element: <GlobalAgentTestHarness onNavigate={onNavigate} />,
      client: {
        agentStatus: () => Promise.resolve({
          runtimeAvailable: true,
          configured: true,
          provider: 'test',
          model: 'test',
          streaming: true,
        }),
        listAgentSessions: () => Promise.resolve({ items: [], total: 0, page: 1, page_size: 30 }),
        getAgentSession: () => Promise.resolve(storedSession),
        createAgentSession,
        getProjectDeliveryGate: () => Promise.resolve({
          project_id: CREATED_PROJECT_ID,
          revision: 1,
          ready: false,
          blockers: [],
        }),
        streamAgentChat,
      },
    });

    const input = screen.getByLabelText('告诉 Agent 你想创作什么');
    fireEvent.change(input, { target: { value: '把最近一场 Mirage 剪成 45 秒高光作品' } });
    fireEvent.click(screen.getByRole('button', { name: '让 Agent 执行' }));

    await waitFor(() => expect(createAgentSession).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(streamAgentChat).toHaveBeenCalledWith(
      expect.objectContaining({
        projectId: null,
        sessionId: SESSION_ID,
        message: '把最近一场 Mirage 剪成 45 秒高光作品',
        workspaceContext: expect.objectContaining({
          projectId: null,
          currentRoute: '/',
        }),
      }),
      expect.any(Function),
    ));
    await waitFor(() =>
      expect(onNavigate).toHaveBeenCalledWith(`/projects/${CREATED_PROJECT_ID}?session=${SESSION_ID}`),
    );
  });

  it('passes activeDemoId from match route context and executes confirmed external CS2 playback requests', async () => {
    const onNavigate = vi.fn();
    const playDemo = vi.fn(async () => ({ pid: 4242, status: 'running' }));
    const appendAgentSessionEntry = vi.fn(async (_sid: string, draft: AgentSessionEntryDraft) => ({
      kind: 'tool_decision' as const,
      id: 'dec-1',
      at: '2026-09-01T10:02:00Z',
      tool_call_id: draft.kind === 'tool_decision' ? draft.tool_call_id : '',
      decision: draft.kind === 'tool_decision' ? draft.decision : 'approved',
      content: draft.content,
    }));

    const session: AgentSession = {
      id: SESSION_ID,
      title: '比赛回放助手',
      created_at: '2026-09-01T10:00:00Z',
      updated_at: '2026-09-01T10:01:00Z',
      entries: [
        { kind: 'user', id: 'u-1', at: '2026-09-01T10:00:10Z', content: '在 CS2 里打开第 12 回合回放' },
        {
          kind: 'assistant',
          id: 'a-1',
          at: '2026-09-01T10:00:15Z',
          request_id: 'req-1',
          retry_of: null,
          content: '已为你准备好隔离沙盒回放请求，请确认启动。',
          status: 'completed',
          tool_calls: [
            {
              id: 'req-1:tool:1',
              name: 'request_confirmation',
              input: {
                action: 'launch_cs2_playback',
                summary: '启动第 12 回合隔离 CS2 回放',
                demoId: DEMO_ID,
                startTick: 38400,
              },
              output: {
                status: 'requires_human_confirmation',
                action: 'launch_cs2_playback',
                summary: '启动第 12 回合隔离 CS2 回放',
              },
              status: 'awaiting_confirmation',
            },
          ],
          error: null,
          metadata: null,
        },
      ],
    };

    useAgentStore.getState().openAgentDrawer();

    renderPage({
      element: <GlobalAgentTestHarness initialPath={`/match/${DEMO_ID}`} onNavigate={onNavigate} />,
      client: {
        agentStatus: () => Promise.resolve({
          runtimeAvailable: true,
          configured: true,
          provider: 'test',
          model: 'test',
          streaming: true,
        }),
        listAgentSessions: () => Promise.resolve({
          items: [{ id: SESSION_ID, title: session.title, created_at: session.created_at, updated_at: session.updated_at, entry_count: 2 }],
          total: 1,
          page: 1,
          page_size: 30,
        }),
        getAgentSession: () => Promise.resolve(session),
        playDemo,
        appendAgentSessionEntry,
      },
    });

    expect(await screen.findByText('当前比赛复盘')).toBeTruthy();
    expect(await screen.findByText('启动第 12 回合隔离 CS2 回放')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '允许启动 CS2 回放' }));

    await waitFor(() => expect(playDemo).toHaveBeenCalledWith(DEMO_ID, { start_tick: 38400 }));
    await waitFor(() => expect(appendAgentSessionEntry).toHaveBeenCalledWith(
      SESSION_ID,
      expect.objectContaining({
        kind: 'tool_decision',
        tool_call_id: 'req-1:tool:1',
        decision: 'approved',
      }),
    ));
  });
});
