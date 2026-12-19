import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { dispatchAgentUiCommand } from '../../../domain/agent/agentUiBridge';
import type { AgentSession, Project, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

const DEMO_ID = '00000000-0000-4000-8000-000000000501';

describe('unified project workspace — CapCut simple mode and first-class Agent collaboration', () => {
  it('opens unseeded first-time workspaces in CapCut simple mode with Agent upfront, hides broadcast clutter, and switches cleanly to Pro mode', async () => {
    renderWorkspace({ lens: 'quick' });

    expect(await screen.findByLabelText('给 Agent 的指令', undefined, { timeout: 5_000 })).toBeTruthy();

    const lensRadios = screen.getByRole('radiogroup', { name: '剪辑视图级别' });
    expect(within(lensRadios).getByRole('radio', { name: '简明' }).getAttribute('aria-checked')).toBe('true');

    // Broadcast NLE clutter is tucked away in Simple mode:
    const programMonitor = document.querySelector('[data-dock-panel="program"]') as HTMLElement;
    expect(screen.queryByRole('button', { name: '工作区布局' })).toBeNull();
    expect(screen.queryByRole('button', { name: '高级时间轴操作' })).toBeNull();
    expect(within(programMonitor).queryByRole('button', { name: 'J 反向播放' })).toBeNull();
    expect(within(programMonitor).queryByLabelText('画布缩放')).toBeNull();

    // Canonical single timeline still shows all tracks and friendly CapCut actions:
    expect(screen.getByRole('button', { name: '添加字幕' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '添加文字' })).toBeTruthy();

    // One-click switch to Pro mode reveals broadcast controls over the exact same EditingDocument:
    fireEvent.click(within(lensRadios).getByRole('radio', { name: '专业' }));
    expect(await screen.findByRole('button', { name: '工作区布局' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '高级时间轴操作' })).toBeTruthy();
  });

  it('picks and inserts CS2 Demo highlights directly inside the editor without leaving the Project workspace', async () => {
    const applyProjectPatch = vi.fn(async () => ({
      project: { ...PROJECT, revision: 2 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000601',
        project_id: PROJECT.id,
        from_revision: 1,
        to_revision: 2,
        author: { kind: 'human' as const },
        status: 'completed' as const,
        summary: '加入 s1mple 四杀破点',
        reverts_change_group_id: null,
        operations: [],
        inverse_operations: [],
        created_at: '2026-09-01T10:00:00Z',
        completed_at: '2026-09-01T10:00:01Z',
      },
    }));

    renderWorkspace({
      lens: 'quick',
      applyProjectPatch,
      listDemos: vi.fn(async () => ({
        items: [
          {
            id: DEMO_ID,
            filename: 'mirage.dem',
            path: 'D:/demos/mirage.dem',
            display_name: 'NAVI vs FaZe',
            map_name: 'de_mirage',
            match_date: '2026-09-01T08:00:00Z',
            cataloged_at: '2026-09-01T08:00:00Z',
            duration_seconds: 2400,
            total_rounds: 24,
            team_a_name: 'NAVI',
            team_b_name: 'FaZe',
            score_team_a: 13,
            score_team_b: 11,
            status: 'ready',
            lifecycle_status: 'ready',
            players: ['s1mple'],
            source: 'local',
            remark: '',
            updated_at: '2026-09-01T08:00:00Z',
          },
        ],
        total: 1,
        page: 1,
        page_size: 40,
      })),
      getAnalysis: vi.fn(async () => ({
        demo_id: DEMO_ID,
        map_name: 'de_mirage',
        tick_rate: 64,
        duration_seconds: 2400,
        teams: [],
        players: [
          {
            id: '76561198034202275',
            name: 's1mple',
            team: 'A',
            kills: 28,
            deaths: 14,
            assists: 4,
            headshot_rate: 0.5,
            kill_death_ratio: 2,
            adr: 105,
          },
        ],
        rounds: [],
        highlights: [
          {
            id: 'hl-4k-a',
            label: 's1mple 四杀破点',
            category: 'multi-kill',
            kind: '4k',
            description: 'A 区狙击连续四杀',
            tags: [],
            victims: [],
            player_id: '76561198034202275',
            round: 18,
            start_tick: 6400,
            end_tick: 6912,
            confidence: 0.95,
          },
        ],
      })),
    });

    const mediaPanel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(within(mediaPanel).getByRole('button', { name: 'Demo 选材' }));

    expect(await screen.findByText('s1mple 四杀破点')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '加入时间轴' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(
      expect.objectContaining({
        project_id: PROJECT.id,
        summary: '加入 s1mple 四杀破点',
        operations: expect.arrayContaining([
          expect.objectContaining({
            op: 'insert_clip',
            track_id: STORY_ID,
          }),
        ]),
      }),
    ));
  });

  it('follows Agent Cursor without stealing Human Selection and surfaces Cross-Lens Change notices in Simple mode', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000701',
      title: 'Agent · 统一作品',
      created_at: '2026-09-01T10:00:00Z',
      updated_at: '2026-09-01T10:02:00Z',
      entries: [
        { kind: 'user', id: 'u-1', at: '2026-09-01T10:01:00Z', content: '给片段加推镜关键帧' },
        {
          kind: 'assistant',
          id: 'a-1',
          at: '2026-09-01T10:02:00Z',
          request_id: 'req-kf',
          retry_of: null,
          content: '已添加关键帧推镜效果。',
          status: 'completed',
          tool_calls: [],
          error: null,
          metadata: null,
        },
      ],
    };
    const keyframedProject: Project = {
      ...PROJECT,
      revision: 2,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) =>
          track.id !== STORY_ID
            ? track
            : {
                ...track,
                clips: track.clips.map((c) =>
                  c.id !== CLIP_B
                    ? c
                    : {
                        ...c,
                        keyframes: [
                          {
                            id: 'kf-1',
                            time: 0,
                            property: 'scale_x',
                            value: 1.15,
                            interpolation: 'linear',
                            in_tangent: 0,
                            out_tangent: 0,
                          },
                        ],
                      },
                ),
              },
        ),
      },
    };
    const agentGroup: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000702',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: session.id, turn_id: 'req-kf' },
      status: 'completed',
      summary: '添加关键帧推镜',
      reverts_change_group_id: null,
      operations: [{ op: 'replace_clip', clip_id: CLIP_B, clip: keyframedProject.document.tracks[0]!.clips[1]! }],
      inverse_operations: [{ op: 'replace_clip', clip_id: CLIP_B, clip: PROJECT.document.tracks[0]!.clips[1]! }],
      created_at: '2026-09-01T10:01:30Z',
      completed_at: '2026-09-01T10:01:31Z',
    };

    renderWorkspace({
      lens: 'quick',
      project: keyframedProject,
      session,
      groups: [agentGroup],
    });

    // Cross-Lens Change disclosure is shown in Simple mode because CLIP_B has keyframes:
    expect(await screen.findByText('这组修改包含多轨或关键帧精细调整')).toBeTruthy();

    // Human Selection starts on CLIP_A; focusing Agent Cursor on CLIP_B seeks playhead to 5s without stealing Human Selection:
    const clipACell = document.querySelector(`[data-timeline-clip-id="${CLIP_A}"]`);
    expect(clipACell?.getAttribute('aria-pressed')).toBe('true');

    dispatchAgentUiCommand({
      action: 'focus_agent_cursor',
      projectId: PROJECT.id,
      cursorClipId: CLIP_B,
      cursorTimeSeconds: 5,
      cursorLabel: '正在调整片段 B 关键帧',
    });

    expect((await screen.findAllByText('正在调整片段 B 关键帧')).length).toBeGreaterThanOrEqual(2);
    expect(document.querySelector('[data-agent-cursor]')).not.toBeNull();
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    await waitFor(() => expect(playhead.getAttribute('aria-valuenow')).toBe('5'));
    // Human Selection remains CLIP_A!
    expect(document.querySelector(`[data-timeline-clip-id="${CLIP_A}"]`)?.getAttribute('aria-pressed')).toBe('true');
    expect(document.querySelector(`[data-timeline-clip-id="${CLIP_B}"]`)?.getAttribute('aria-pressed')).toBe('false');

    // Clicking "切到专业视图查看" switches lens to multitrack:
    fireEvent.click(screen.getByRole('button', { name: '切到专业视图查看' }));
    expect(await screen.findByRole('button', { name: '工作区布局' })).toBeTruthy();
  });
});
