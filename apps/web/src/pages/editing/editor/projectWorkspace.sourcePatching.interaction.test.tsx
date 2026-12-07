import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { MediaAsset, Project, ProjectPatch, ProjectPatchResult } from '../../../shared/desktop/dto';
import { PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, mediaDragEvent, mediaDragTransfer, openSourcePreview, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — source patching', () => {
  it('creates one audio track in the same Project Patch when an imported audio asset has no target', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.filter((track) => track.id === STORY_ID),
      },
    };
    const asset: MediaAsset = {
      id: 'asset-voice',
      project_id: PROJECT.id,
      path: 'D:\\media\\voice.wav',
      name: 'Voice',
      kind: 'audio',
      duration_seconds: 3,
      width: null,
      height: null,
      file_size: 2_048,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.2, 0.8],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    let serverProject = project;
    const applyProjectPatch = vi.fn(async (patch: ProjectPatch): Promise<ProjectPatchResult> => {
      const operation = patch.operations[0];
      if (operation?.op !== 'insert_track') throw new Error('expected one inserted track');
      const actualTrack = {
        ...operation.track,
        id: '00000000-0000-4000-8000-000000000098',
        clips: operation.track.clips.map((clip) => ({
          ...clip,
          id: '00000000-0000-4000-8000-000000000097',
        })),
      };
      const updatedProject: Project = {
        ...project,
        revision: 2,
        document: {
          ...project.document,
          tracks: [...project.document.tracks, actualTrack],
        },
      };
      serverProject = updatedProject;
      return {
        project: updatedProject,
        change_group: {
          id: '00000000-0000-4000-8000-000000000099',
          project_id: project.id,
          from_revision: 1,
          to_revision: 2,
          author: patch.author,
          status: 'completed',
          summary: patch.summary,
          reverts_change_group_id: null,
          operations: [{ ...operation, track: actualTrack }],
          inverse_operations: [{ op: 'remove_track', track_id: actualTrack.id }],
          created_at: PROJECT.updated_at,
          completed_at: PROJECT.updated_at,
        },
      };
    });
    renderWorkspace({
      project,
      assets: [asset],
      applyProjectPatch,
      getProject: () => Promise.resolve(serverProject),
    });

    await openSourcePreview();
    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 Voice' }));
    expect(within(screen.getByRole('region', {name: '源预览'})).getByText('A → 新建音频轨道')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '在播放头插入 Voice' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [{
        op: 'insert_track',
        index: 1,
        track: expect.objectContaining({
          kind: 'audio',
          clips: [expect.objectContaining({ name: 'Voice', placement: expect.objectContaining({ start: 0, duration: 3 }) })],
        }),
      }],
    })));
    expect(await screen.findByText('目标：Story')).toBeTruthy();
    const voiceItems = within(panel).getAllByRole('option', { name: '选择素材 Voice' });
    expect(voiceItems).toHaveLength(1);
    expect(voiceItems[0]?.getAttribute('aria-description')).toBe('已录制');
  });

  it('source-patches an AV clip onto linked free video and audio tracks in one Project Patch', async () => {
    const bRollTrackId = '00000000-0000-4000-8000-000000000094';
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: [
          ...PROJECT.document.tracks,
          {
            id: bRollTrackId,
            name: 'B-Roll',
            kind: 'video',
            order: 2,
            muted: false,
            solo: false,
            volume: 1,
            pan: 0,
            keyframes: [],
            locked: false,
            hidden: false,
            clips: [],
          },
        ],
      },
    };
    const asset: MediaAsset = {
      id: 'asset-av',
      project_id: PROJECT.id,
      path: 'D:\\media\\av.mp4',
      name: 'AV source',
      kind: 'video',
      duration_seconds: 8,
      width: 1920,
      height: 1080,
      file_size: 8_192,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.2, 0.8],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, assets: [asset], applyProjectPatch });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('button', { name: '设为目标轨道 B-Roll' }));
    fireEvent.click(screen.getByRole('option', { name: '选择素材 AV source' }));
    expect(screen.getByRole('button', { name: '包含源视频' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByRole('button', { name: '包含源音频' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByText('V → B-Roll · A → Music')).toBeTruthy();
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 400, left: 0, width: 1_000, height: 400, toJSON: () => ({}),
    });
    const source = screen.getByRole('option', { name: '选择素材 AV source' });
    const bRoll = screen.getByRole('group', { name: 'B-Roll' });
    const dataTransfer = mediaDragTransfer();
    fireEvent(source, mediaDragEvent('dragstart', dataTransfer));
    fireEvent(bRoll, mediaDragEvent('dragover', dataTransfer, { clientX: 200, ctrlKey: true }));
    fireEvent(bRoll, mediaDragEvent('drop', dataTransfer, { clientX: 200, ctrlKey: true }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: bRollTrackId,
          clips: [expect.objectContaining({
            name: 'AV source',
            link_group_id: expect.any(String),
            placement: expect.objectContaining({ start: 0, duration: 8, volume: 0 }),
          })],
        }),
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [expect.objectContaining({
            name: 'AV source',
            link_group_id: expect.any(String),
            placement: expect.objectContaining({ start: 0, duration: 8, volume: 1 }),
          })],
        }),
      ],
    })));
    const operations = applyProjectPatch.mock.calls[0]?.[0].operations as ProjectPatch['operations'];
    const video = operations[0]?.op === 'replace_track_clips' ? operations[0].clips[0] : null;
    const audio = operations[1]?.op === 'replace_track_clips' ? operations[1].clips[0] : null;
    expect(video?.link_group_id).toBe(audio?.link_group_id);
  });

  it('can disable the source audio patch without creating a silent companion track', async () => {
    const bRollTrackId = '00000000-0000-4000-8000-000000000095';
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: [...PROJECT.document.tracks, {
          id: bRollTrackId,
          name: 'Silent B-Roll',
          kind: 'video',
          order: 2,
          muted: false,
          solo: false,
          volume: 1,
          pan: 0,
          keyframes: [],
          locked: false,
          hidden: false,
          clips: [],
        }],
      },
    };
    const asset: MediaAsset = {
      id: 'asset-silent-av',
      project_id: PROJECT.id,
      path: 'D:\\media\\silent-av.mp4',
      name: 'Silent source',
      kind: 'video',
      duration_seconds: 4,
      width: 1920,
      height: 1080,
      file_size: 4_096,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.2],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, assets: [asset], applyProjectPatch });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('button', { name: '设为目标轨道 Silent B-Roll' }));
    fireEvent.click(screen.getByRole('option', { name: '选择素材 Silent source' }));
    fireEvent.click(screen.getByRole('button', { name: '包含源音频' }));
    expect(screen.getByText('V → Silent B-Roll')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '在播放头插入 Silent source' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: bRollTrackId },
      operations: [{
        op: 'replace_track_clips',
        track_id: bRollTrackId,
        clips: [expect.objectContaining({
          link_group_id: null,
          placement: expect.objectContaining({ volume: 0 }),
        })],
      }],
    })));
  });

});
