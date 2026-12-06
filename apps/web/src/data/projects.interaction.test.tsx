import { useQuery } from '@tanstack/react-query';
import { act, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it } from 'vitest';

import { DesktopError } from '../shared/desktop/client';
import type { Project } from '../shared/desktop/dto';
import { dataErrorMessage } from './errors';
import { qk } from './keys';
import { useDeleteProject, useProject, useProjects } from './projects';
import { countingStub, renderDataHook } from './test/renderDataHook';

const PROJECT: Project = {
  id: 'project-1',
  name: 'Mirage Highlights',
  revision: 2,
  document: {
    width: 1920,
    height: 1080,
    fps: 60,
    duration_seconds: 12,
    story_track_id: 'story-1',
    tracks: [],
    markers: [],
    settings: {
      source_demo_ids: [],
      ripple_sequence_markers: false,
      use_media_proxies: false,
    },
  },
  created_at: '2026-08-15T10:00:00Z',
  updated_at: '2026-08-15T10:30:00Z',
};

describe('useDeleteProject', () => {
  it('deletes the project, drops its detail cache without refetching it, and invalidates lists, tasks, and media assets', async () => {
    const list = countingStub([PROJECT]);
    const detail = countingStub(PROJECT);
    const remove = countingStub<void>(undefined);
    const tasks = countingStub({ items: [], total: 0, page: 1, page_size: 20 });
    const media = countingStub({ items: [] });

    const { result, queryClient } = renderDataHook(
      () => {
        const [activeProjectId, setActiveProjectId] = useState<string | null>(PROJECT.id);
        return {
          setActiveProjectId,
          list: useProjects(),
          detail: useProject(activeProjectId),
          tasks: useQuery({
            queryKey: qk.tasks.feed({}),
            queryFn: () => tasks.call(),
          }),
          media: useQuery({
            queryKey: qk.media.assets(null),
            queryFn: () => media.call(),
          }),
          remove: useDeleteProject(),
        };
      },
      {
        client: {
          listProjects: list.call,
          getProject: detail.call,
          deleteProject: remove.call,
        },
      },
    );

    await waitFor(() => {
      expect(result.current.list.isSuccess).toBe(true);
      expect(result.current.detail.isSuccess).toBe(true);
      expect(result.current.tasks.isSuccess).toBe(true);
      expect(result.current.media.isSuccess).toBe(true);
    });

    list.succeed([]);
    await act(async () => {
      await result.current.remove.mutateAsync(PROJECT.id);
      // Mirrors ProjectWorkspacePage navigating away once deletion succeeds.
      result.current.setActiveProjectId(null);
    });

    expect(remove.calls()).toBe(1);
    expect(remove.lastArgs()).toEqual([PROJECT.id]);
    await waitFor(() => {
      expect(list.calls()).toBe(2);
      expect(tasks.calls()).toBe(2);
      expect(media.calls()).toBe(2);
    });
    expect(detail.calls()).toBe(1);
    expect(queryClient.getQueryData(qk.projects.detail(PROJECT.id))).toBeUndefined();
  });

  it('surfaces conflict errors without invalidating caches on failure', async () => {
    const list = countingStub([PROJECT]);
    const remove = countingStub<void>(undefined);
    remove.fail(new DesktopError('Project cannot be deleted while an export job is active', 409, 'conflict'));

    const { result } = renderDataHook(
      () => ({
        list: useProjects(),
        remove: useDeleteProject(),
      }),
      {
        client: {
          listProjects: list.call,
          deleteProject: remove.call,
        },
      },
    );

    await waitFor(() => {
      expect(result.current.list.isSuccess).toBe(true);
    });

    await act(async () => {
      await result.current.remove.mutateAsync(PROJECT.id).catch(() => undefined);
    });

    await waitFor(() => {
      expect(result.current.remove.isError).toBe(true);
    });
    expect(dataErrorMessage(result.current.remove.error)).toBe(
      'Project cannot be deleted while an export job is active',
    );
    expect(list.calls()).toBe(1);
  });
});
