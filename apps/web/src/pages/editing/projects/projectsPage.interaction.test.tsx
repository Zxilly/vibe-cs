import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, TimelineClip } from '../../../shared/desktop/dto';
import { renderPage } from '../../../test/renderPage';
import { ProjectsPage } from './ProjectsPage';

const PROJECT: Project = {
  id: '00000000-0000-4000-8000-000000000001',
  name: 'Mirage 残局',
  revision: 2,
  document: {
    width: 1920,
    height: 1080,
    fps: 60,
    duration_seconds: 32,
    story_track_id: '00000000-0000-4000-8000-000000000002',
    tracks: [{
      id: '00000000-0000-4000-8000-000000000002',
      name: 'Story',
      kind: 'video',
      order: 0,
      muted: false,
      solo: false,
      volume: 1,
      pan: 0,
      keyframes: [],
      locked: false,
      hidden: false,
      clips: [],
    }],
    markers: [],
    settings: { source_demo_ids: [], ripple_sequence_markers: false, use_media_proxies: false },
  },
  created_at: '2026-08-19T00:00:00Z',
  updated_at: '2026-08-19T01:00:00Z',
};

const CLIP: TimelineClip = {
  id: '00000000-0000-4000-8000-000000000010',
  name: '残局片段',
  capture_intent: null,
  material: { kind: 'asset', asset_id: 'asset-1', media_duration_seconds: 32 },
  placement: { start: 0, duration: 32, source_in: 0, source_out: 32, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  effects: [],
  transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
  text: null,
  metadata: {},
  group_id: null,
  link_group_id: null,
  keyframes: [],
  speed_segments: [],
};

const PLANNED: TimelineClip = {
  ...CLIP,
  id: '00000000-0000-4000-8000-000000000011',
  material: { kind: 'planned' },
  capture_intent: {
    demo_id: 'demo-a', highlight_id: null, player_id: 'player-a',
    start_tick: 10_000, end_tick: 10_384, pre_roll_seconds: 0, post_roll_seconds: 0,
    victim_pov: false, camera_keys: [], camera_style: 'pov', presentation: null,
  },
};

describe('/projects', () => {
  it('renders only canonical projects and links by the real project id', async () => {
    renderPage({
      element: <ProjectsPage />,
      client: { listProjects: () => Promise.resolve([PROJECT]) },
      route: '/projects',
    });

    const link = await screen.findByRole('link', { name: 'Mirage 残局' });
    expect(link.getAttribute('href')).toBe(`/projects/${PROJECT.id}`);
    expect(screen.getByText('1920 × 1080 · 60 fps')).toBeTruthy();
    expect(screen.getByText('还没有素材')).toBeTruthy();
    expect(screen.getByText('00:32')).toBeTruthy();
    expect(screen.getByText('最近更新')).toBeTruthy();
    // The title stays the only anchor; its box is stretched over the card.
    expect(link.className).toContain('after:inset-0');
    expect(link.closest('[data-project-card]')?.className).toContain('relative');
  });

  it('offers 继续剪辑 as a secondary link beside the one primary 新建作品', async () => {
    renderPage({
      element: <ProjectsPage />,
      client: { listProjects: () => Promise.resolve([PROJECT]) },
      route: '/projects',
    });

    const resume = await screen.findByRole('link', { name: '继续剪辑' });
    expect(resume.getAttribute('href')).toBe(`/projects/${PROJECT.id}`);
    // Button's tests own the secondary contrast tokens; this page owns emphasis.
    expect(resume.className).not.toContain('bg-accent');
    expect(document.querySelectorAll('.bg-accent.text-on-accent')).toHaveLength(1);
  });

  it.each([
    ['a Timeline without clips', [], { ready: false, blockers: [] }, 'idle', '待添加片段'],
    ['clips the recorder can fill', [PLANNED, { ...PLANNED, id: 'clip-2' }, CLIP], { ready: false, blockers: [{ clip_id: PLANNED.id, state: 'unrecorded' }, { clip_id: 'clip-2', state: 'stale' }] }, 'warn', '2 段待录制'],
    ['clips recording cannot fill', [CLIP], { ready: false, blockers: [{ clip_id: CLIP.id, state: 'unbound' }] }, 'warn', '1 段素材需检查'],
    ['every clip ready', [CLIP], { ready: true, blockers: [] }, 'ok', '可以导出'],
  ] as const)('names the next step for %s', async (_case, clips, gate, status, text) => {
    const project = { ...PROJECT, document: { ...PROJECT.document, tracks: PROJECT.document.tracks.map((track) => ({ ...track, clips: [...clips] })) } };
    const { container } = renderPage({
      element: <ProjectsPage />,
      client: {
        listProjects: () => Promise.resolve([project]),
        getProjectDeliveryGate: (id: string) => Promise.resolve({ project_id: id, revision: PROJECT.revision, ...gate }),
      },
      route: '/projects',
    });

    expect(await screen.findByText(text)).toBeTruthy();
    expect(container.querySelector('[data-project-next-step]')?.getAttribute('data-project-next-step')).toBe(status);
    expect(container.querySelector('[data-project-next-step] [data-status]')?.getAttribute('data-status')).toBe(status);
  });

  it('keeps a failed load distinct from an empty library and recovers through retry', async () => {
    const listProjects = vi.fn()
      .mockRejectedValueOnce(new Error('Library unavailable'))
      .mockResolvedValue([PROJECT]);
    renderPage({
      element: <ProjectsPage />,
      client: { listProjects },
      route: '/projects',
    });

    expect(await screen.findByRole('alert')).toBeTruthy();
    expect(screen.queryByText('还没有作品')).toBeNull();
    expect(screen.queryByText('0 个作品')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '重新加载' }));
    expect(await screen.findByRole('link', { name: 'Mirage 残局' })).toBeTruthy();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByText('1 个作品')).toBeTruthy();
  });

  it('only shows readiness for the same project revision as the card', async () => {
    const project = { ...PROJECT, document: { ...PROJECT.document, tracks: PROJECT.document.tracks.map((track) => ({ ...track, clips: [CLIP] })) } };
    const newerProject = { ...project, id: '00000000-0000-4000-8000-000000000003', name: 'Mirage 新剪辑', revision: 3 };
    renderPage({
      element: <ProjectsPage />,
      client: {
        listProjects: () => Promise.resolve([project, newerProject]),
        getProjectDeliveryGate: (id: string) => Promise.resolve({ project_id: id, revision: 2, ready: true, blockers: [] }),
      },
      route: '/projects',
    });

    await screen.findByText('可以导出');
    const currentCard = screen.getByRole('link', { name: 'Mirage 残局' }).closest('article')!;
    const staleCard = screen.getByRole('link', { name: 'Mirage 新剪辑' }).closest('article')!;
    expect(within(currentCard).getByText('可以导出')).toBeTruthy();
    expect(within(staleCard).queryByText('可以导出')).toBeNull();
    expect(within(staleCard).getByText(/素材状态待更新/)).toBeTruthy();
    expect(within(staleCard).queryByText(/正在检查素材/)).toBeNull();
    expect(staleCard.querySelector('[data-project-next-step]')).toBeNull();
  });

  it('offers to clear a search that matched nothing instead of a second 新建作品', async () => {
    renderPage({
      element: <ProjectsPage />,
      client: { listProjects: () => Promise.resolve([PROJECT]) },
      route: '/projects',
    });

    await screen.findByRole('link', { name: 'Mirage 残局' });
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索作品' }), { target: { value: 'zzzz' } });
    expect(await screen.findByRole('heading', { name: '没有匹配的作品' })).toBeTruthy();
    expect(screen.getAllByRole('button', { name: '新建作品' })).toHaveLength(1);

    fireEvent.click(screen.getByRole('button', { name: '清空搜索' }));
    expect(await screen.findByRole('link', { name: 'Mirage 残局' })).toBeTruthy();
  });

  it('sorts by name or recent changes while retaining the search', async () => {
    const recent = { ...PROJECT, id: 'recent', name: 'Mirage 10', updated_at: '2026-08-20T01:00:00Z' };
    const older = { ...PROJECT, id: 'older', name: 'Mirage 2' };
    renderPage({
      element: <ProjectsPage />,
      client: { listProjects: () => Promise.resolve([older, recent, { ...PROJECT, id: 'dust', name: 'Dust II' }]) },
      route: '/projects',
    });
    await screen.findByRole('link', { name: 'Mirage 10' });
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索作品' }), { target: { value: 'Mirage' } });
    const visibleIds = () => [...document.querySelectorAll('[data-project-card]')].map((card) => card.getAttribute('data-project-card'));
    expect(visibleIds()).toEqual(['recent', 'older']);
    fireEvent.change(screen.getByRole('combobox', { name: '作品排序' }), { target: { value: 'name' } });
    expect(visibleIds()).toEqual(['older', 'recent']);
    expect(screen.getByRole<HTMLInputElement>('searchbox', { name: '搜索作品' }).value).toBe('Mirage');
    fireEvent.change(screen.getByRole('combobox', { name: '作品排序' }), { target: { value: 'updated' } });
    expect(visibleIds()).toEqual(['recent', 'older']);
  });

  it('offers a single create action in an empty project library', async () => {
    renderPage({ element: <ProjectsPage />, client: { listProjects: () => Promise.resolve([]) }, route: '/projects' });
    await screen.findByRole('heading', { name: '还没有作品' });
    expect(screen.getAllByRole('button', { name: '新建作品' })).toHaveLength(1);
  });

  it('creates one canonical project without a Plan/Montage/Editor source kind', async () => {
    let completeCreate!: (project: Project) => void;
    const createProject = vi.fn(() => new Promise<Project>((resolve) => { completeCreate = resolve; }));
    renderPage({
      element: <ProjectsPage />,
      client: {
        listProjects: () => Promise.resolve([]),
        createProject,
      },
      route: '/projects',
    });

    await screen.findByText('还没有作品');
    fireEvent.click(screen.getAllByRole('button', { name: '新建作品' })[0]!);
    await waitFor(() => {
      expect(createProject).toHaveBeenCalledWith({
        name: '新作品',
        width: 1920,
        height: 1080,
        fps: 60,
        source_demo_ids: [],
      });
    });
    const pendingActions = await screen.findAllByRole('button', { name: '正在创建…' });
    for (const button of pendingActions) {
      expect((button as HTMLButtonElement).disabled).toBe(true);
      expect(button.getAttribute('aria-busy')).toBe('true');
      fireEvent.click(button);
    }
    expect(createProject).toHaveBeenCalledTimes(1);
    await act(async () => completeCreate(PROJECT));
  });

  it('renames and deletes a project from its card overflow menu', async () => {
    const applyProjectPatch = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, name: 'Mirage 决赛', revision: PROJECT.revision + 1 },
      change_group: {
        id: 'cg-1', project_id: PROJECT.id, from_revision: PROJECT.revision, to_revision: PROJECT.revision + 1,
        author: { kind: 'human' }, status: 'completed', summary: '重命名作品', reverts_change_group_id: null,
        operations: [], inverse_operations: [], created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
      },
    }));
    const deleteProject = vi.fn(() => Promise.resolve(undefined));
    renderPage({
      element: <ProjectsPage />,
      client: {
        listProjects: () => Promise.resolve([PROJECT]),
        applyProjectPatch,
        deleteProject,
      },
      route: '/projects',
    });

    await screen.findByRole('link', { name: 'Mirage 残局' });
    fireEvent.pointerDown(screen.getByRole('button', { name: 'Mirage 残局 的更多操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByRole('menuitem', { name: '重命名作品…' }));
    const renameDialog = await screen.findByRole('dialog', { name: '重命名作品' });
    fireEvent.change(within(renameDialog).getByRole('textbox', { name: '作品名称' }), { target: { value: 'Mirage 决赛' } });
    fireEvent.click(within(renameDialog).getByRole('button', { name: '保存名称' }));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      project_id: PROJECT.id,
      operations: [{ op: 'rename_project', name: 'Mirage 决赛' }],
    })));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '重命名作品' })).toBeNull());

    fireEvent.pointerDown(screen.getByRole('button', { name: 'Mirage 残局 的更多操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByRole('menuitem', { name: '删除作品…' }));
    const deleteDialog = await screen.findByRole('dialog', { name: '删除这个作品？' });
    fireEvent.click(within(deleteDialog).getByRole('button', { name: '删除作品' }));
    await waitFor(() => expect(deleteProject).toHaveBeenCalledWith(PROJECT.id));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '删除这个作品？' })).toBeNull());
  });
});
