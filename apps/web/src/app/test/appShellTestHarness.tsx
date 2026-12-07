import { createMemoryRouter } from 'react-router-dom';

import { DesktopClientProvider, type DesktopClient, type DesktopClientStub } from '../../data/desktopClient';
import type { Project } from '../../shared/desktop/dto';
import { AppShell } from '../AppShell';

/** The reader's own work, as the palette's 作品 group will list it. */
export const COLOGNE: Project = {
  id: '80000000-0000-4000-8000-000000000042',
  name: 'NiKo · Cologne BO5 · 3分钟',
  revision: 12,
  document: {
    width: 1920,
    height: 1080,
    fps: 60,
    duration_seconds: 0,
    story_track_id: 'track-1',
    tracks: [],
    markers: [],
    settings: { source_demo_ids: [], ripple_sequence_markers: true, use_media_proxies: false },
  },
  created_at: '2026-09-01T00:00:00Z',
  updated_at: '2026-09-10T00:00:00Z',
};

export function objectSearchClient(overrides: DesktopClientStub = {}): DesktopClientStub {
  const empty = { items: [], total: 0, page: 1, page_size: 8 };
  return {
    listProjects: () => Promise.resolve([COLOGNE]),
    listDemos: () => Promise.resolve(empty),
    listPlayers: () => Promise.resolve({
      ...empty,
      coverage: { projected_demos: 0, total_analyses: 0, projection_complete: true },
    }),
    listActivities: () => Promise.resolve({
      items: [],
      total: 0,
      page: 1,
      page_size: 50,
      summary: { total: 0, active: 0, failed: 0, completed: 0, cancelled: 0 },
    }),
    ...overrides,
  };
}

export function shellRouter(initial = '/library', client?: DesktopClientStub) {
  const shell = <AppShell adapter={null} />;
  return createMemoryRouter(
    [
      {
        path: '/',
        element: client === undefined
          ? shell
          : <DesktopClientProvider client={client as DesktopClient}>{shell}</DesktopClientProvider>,
        children: [
          { index: true, element: <span data-page="home">工作台内容</span> },
          { path: 'library', element: <span data-page="library">资料库内容</span> },
          { path: 'players', element: <span data-page="players">玩家内容</span> },
          { path: 'tasks', element: <span data-page="tasks">任务内容</span> },
          { path: 'settings', element: <span data-page="settings">设置内容</span> },
          { path: 'projects/:projectId', element: <span data-page="project">作品内容</span> },
          { path: 'delivery', element: <span data-page="delivery">成品内容</span> },
        ],
      },
    ],
    { initialEntries: [initial] },
  );
}
