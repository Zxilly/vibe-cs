import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { MediaAsset, Project } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, mediaDragEvent, mediaDragTransfer, openSourcePreview, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — media drag, overwrite and replace', () => {
  it('drags Project Media onto Story through shared Timeline geometry and Ctrl Insert semantics', async () => {
    const asset: MediaAsset = {
      id: 'asset-drag-video',
      project_id: PROJECT.id,
      path: 'D:\\media\\drag.mp4',
      name: 'Drag angle',
      kind: 'video',
      duration_seconds: 6,
      width: 1920,
      height: 1080,
      file_size: 8_192,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ assets: [asset], applyProjectPatch });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 400, left: 0, width: 1_000, height: 400, toJSON: () => ({}),
    });
    const source = screen.getByRole('option', { name: '选择素材 Drag angle' });
    const story = screen.getByRole('group', { name: 'Story' });
    const dataTransfer = mediaDragTransfer();

    fireEvent(source, mediaDragEvent('dragstart', dataTransfer));
    expect(source.getAttribute('draggable')).toBe('true');
    fireEvent(story, mediaDragEvent('dragover', dataTransfer, { clientX: 200, ctrlKey: true }));
    expect(screen.getByLabelText('素材落点 Story').textContent).toContain('插入');
    fireEvent(story, mediaDragEvent('drop', dataTransfer, { clientX: 200, ctrlKey: true }));
    expect(screen.queryByLabelText('素材落点 Story')).toBeNull();

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: STORY_ID },
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ name: 'Drag angle', placement: expect.objectContaining({ start: 0, duration: 6 }) }),
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 6 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 11 }) }),
        ],
      })],
    })));
  });

  it('rejects the derived Story audio row and drops audio on a real free-positioned target', async () => {
    const asset: MediaAsset = {
      id: 'asset-drag-audio',
      project_id: PROJECT.id,
      path: 'D:\\media\\drag.wav',
      name: 'Drag bed',
      kind: 'audio',
      duration_seconds: 4,
      width: null,
      height: null,
      file_size: 4_096,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.1, 0.5],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ assets: [asset], applyProjectPatch });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 400, left: 0, width: 1_000, height: 400, toJSON: () => ({}),
    });
    const source = screen.getByRole('option', { name: '选择素材 Drag bed' });
    const derived = screen.getByRole('group', { name: 'Story 音频' });
    const music = screen.getByRole('group', { name: 'Music' });
    const dataTransfer = mediaDragTransfer();

    fireEvent(source, mediaDragEvent('dragstart', dataTransfer));
    fireEvent(derived, mediaDragEvent('dragover', dataTransfer, { clientX: 200 }));
    expect(dataTransfer.dropEffect).toBe('none');
    expect(screen.queryByLabelText('素材落点 Story 音频')).toBeNull();

    fireEvent(music, mediaDragEvent('dragover', dataTransfer, { clientX: 200 }));
    expect(screen.getByLabelText('素材落点 Music').textContent).toContain('覆盖');
    fireEvent(music, mediaDragEvent('drop', dataTransfer, { clientX: 200 }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: '00000000-0000-4000-8000-000000000013' },
      operations: [{
        op: 'replace_track_clips',
        track_id: '00000000-0000-4000-8000-000000000013',
        clips: [expect.objectContaining({ name: 'Drag bed', placement: expect.objectContaining({ start: 0, duration: 4 }) })],
      }],
    })));
  });

  it('overwrites Story media at the transport without rippling the later timeline', async () => {
    const asset: MediaAsset = {
      id: 'asset-overwrite',
      project_id: PROJECT.id,
      path: 'D:\\media\\overwrite.mp4',
      name: 'Overwrite angle',
      kind: 'video',
      duration_seconds: 6,
      width: 1920,
      height: 1080,
      file_size: 2_048,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ assets: [asset], applyProjectPatch });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('option', { name: '选择素材 Overwrite angle' }));
    fireEvent.click(screen.getByRole('button', { name: '在播放头覆盖 Overwrite angle' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ name: 'Overwrite angle', placement: expect.objectContaining({ start: 0, duration: 6 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 6, duration: 4, source_in: 1 }) }),
        ],
      })],
    })));
  });

  it('replaces the selected Timeline clip source while preserving its edit and authored attributes', async () => {
    const asset: MediaAsset = {
      id: 'asset-replacement',
      project_id: PROJECT.id,
      path: 'D:\\media\\replacement.mp4',
      name: 'Replacement angle',
      kind: 'video',
      duration_seconds: 12,
      width: 1920,
      height: 1080,
      file_size: 4_096,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const authoredProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transform: { ...candidate.transform, x: 40 },
            effects: [{ id: 'blur', kind: 'blur', enabled: true, parameters: { radius: 3 } }],
            keyframes: [{ id: 'opacity', time: 1, property: 'opacity', value: 0.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  }],
          }),
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: authoredProject, assets: [asset], applyProjectPatch });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('option', { name: '选择素材 Replacement angle' }));
    fireEvent.click(screen.getByRole('button', { name: '用 Replacement angle 替换所选片段' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'time_range', start: 0, end: 5 },
      operations: [{
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({
          id: CLIP_A,
          name: 'Replacement angle',
          material: { kind: 'asset', asset_id: 'asset-replacement', media_duration_seconds: 12 },
          placement: expect.objectContaining({ start: 0, duration: 5, source_in: 0, source_out: 5 }),
          transform: expect.objectContaining({ x: 40 }),
          effects: [expect.objectContaining({ id: 'blur', kind: 'blur' })],
          keyframes: [expect.objectContaining({ id: 'opacity', property: 'opacity' })],
        }),
      }],
    })));
  });

  it('routes imported audio to the audio target without rippling Story', async () => {
    const asset: MediaAsset = {
      id: 'asset-audio',
      project_id: PROJECT.id,
      path: 'D:\\media\\bed.wav',
      name: 'Bed',
      kind: 'audio',
      duration_seconds: 6,
      width: null,
      height: null,
      file_size: 4_096,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.1, 0.5, 0.2],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ assets: [asset], applyProjectPatch });

    await openSourcePreview();
    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 Bed' }));
    expect(within(screen.getByRole('region', {name: '源预览'})).getByText('A → Music')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '在播放头插入 Bed' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: '00000000-0000-4000-8000-000000000013' },
      operations: [{
        op: 'replace_track_clips',
        track_id: '00000000-0000-4000-8000-000000000013',
        clips: [expect.objectContaining({
          name: 'Bed',
          placement: expect.objectContaining({ start: 0, duration: 6 }),
        })],
      }],
    })));
  });

});
