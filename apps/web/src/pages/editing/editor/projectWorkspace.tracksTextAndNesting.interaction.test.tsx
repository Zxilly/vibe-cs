import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { ExportJobRecord, Project, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { unavailableNativeShell, type NativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, PROJECT, STORY_ID, clip } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openDisplayCommands, renderWorkspace, runAddCommand, runTimelineCommand, runTrackCommand, showAdvancedTimeline, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — tracks, text, captions, previews and nesting', () => {
  it('adds and removes real timeline tracks through Project operations', async () => {
    const addPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: addPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runAddCommand('添加文字轨道');

    await waitFor(() => expect(addPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'insert_track',
        index: 2,
        track: expect.objectContaining({ name: '文字 1', kind: 'text', order: 2, clips: [] }),
      })],
    })));
  });

  it('creates an editable text clip at the playhead through one Project operation', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runAddCommand('在播放头添加文字');
    const drawer = await screen.findByRole('dialog', { name: '添加文字' });
    fireEvent.change(within(drawer).getByLabelText('文字内容'), { target: { value: 'Lower third' } });
    fireEvent.change(within(drawer).getByLabelText('持续时间（秒）'), { target: { value: '3' } });
    fireEvent.click(within(drawer).getByRole('button', { name: '添加文字' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [{
        op: 'insert_track',
        index: PROJECT.document.tracks.length,
        track: expect.objectContaining({
          kind: 'text',
          clips: [expect.objectContaining({
            name: 'Lower third',
            capture_intent: null,
            material: { kind: 'planned' },
            placement: expect.objectContaining({ start: 0, duration: 3, source_in: 0, source_out: 3 }),
            transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
            text: expect.objectContaining({
              content: 'Lower third',
              font_family: 'Arial',
              font_size: 72,
              color: '#FFFFFF',
              background: '#000000',
              align: 'center',
            }),
          })],
        }),
      }],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('creates a canonical caption clip with caption defaults through one Project operation', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runAddCommand('在播放头添加字幕');
    const drawer = await screen.findByRole('dialog', { name: '添加字幕' });
    fireEvent.change(within(drawer).getByLabelText('字幕内容'), { target: { value: 'Watch connector.' } });
    fireEvent.change(within(drawer).getByLabelText('持续时间（秒）'), { target: { value: '2.5' } });
    fireEvent.click(within(drawer).getByRole('button', { name: '添加字幕' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'insert_track',
        index: PROJECT.document.tracks.length,
        track: expect.objectContaining({
          name: '字幕 1',
          kind: 'caption',
          clips: [expect.objectContaining({
            name: 'Watch connector.',
            material: { kind: 'planned' },
            placement: expect.objectContaining({ start: 0, duration: 2.5 }),
            transform: expect.objectContaining({ y: 360 }),
            text: expect.objectContaining({ content: 'Watch connector.', font_size: 48 }),
          })],
        }),
      }],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('navigates caption cues and exports the visible caption tracks as SRT', async () => {
    const caption = (id: string, start: number, content: string): TimelineClip => ({
      ...clip(id, content),
      placement: { ...clip(id, content).placement, start, duration: 2, source_out: 2 },
      transform: { ...clip(id, content).transform, y: 360 },
      text: { content, font_family: 'Arial', font_asset_id: null, font_size: 48, color: '#FFFFFF', background: '#000000', align: 'center' },
    });
    const captionTrack: TimelineTrack = {
      id: '00000000-0000-4000-8000-000000000515',
      name: 'English',
      kind: 'caption',
      order: 2,
      muted: false,
      solo: false,
      volume: 1,
      pan: 0,
      keyframes: [],
      locked: false,
      hidden: false,
      clips: [
        caption('00000000-0000-4000-8000-000000000516', 2, 'First cue'),
        caption('00000000-0000-4000-8000-000000000517', 5, 'Second cue'),
      ],
    };
    const saveBytes = vi.fn<NativeShell['saveBytes']>(() => Promise.resolve('C:\\Temp\\captions.srt'));
    renderWorkspace({
      project: { ...PROJECT, document: { ...PROJECT.document, tracks: [...PROJECT.document.tracks, captionTrack] } },
      shell: { ...unavailableNativeShell, available: true, saveBytes },
    });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    fireEvent.click(screen.getByRole('button', {name: '下一个字幕'}));
    await waitFor(() => expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(2));
    expect(screen.getByRole('button', { name: /First cue 2\.0s/u }).className).toContain('after:border-accent');
    fireEvent.click(screen.getByRole('button', { name: '下一个字幕' }));
    await waitFor(() => expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(5));
    fireEvent.click(screen.getByRole('button', { name: '上一个字幕' }));
    await waitFor(() => expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(2));

    fireEvent.click(screen.getByRole('button', { name: '导出 SRT 字幕' }));
    await waitFor(() => expect(saveBytes).toHaveBeenCalledTimes(1));
    const options = saveBytes.mock.calls[0]![0];
    expect(options.defaultFileName).toBe('captions.srt');
    expect(new TextDecoder().decode(options.bytes)).toContain('00:00:02,000 --> 00:00:04,000\r\nFirst cue');
    expect(new TextDecoder().decode(options.bytes)).toContain('00:00:05,000 --> 00:00:07,000\r\nSecond cue');
  });

  it('renders the exact In/Out range through the preview route', async () => {
    const renderProjectPreview = vi.fn(() => Promise.resolve({ job_id: 'preview-job', status: 'running' }));
    renderWorkspace({ renderProjectPreview });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(timeline, { key: 'i' });
    stepTimelineSeconds(playhead, 5);
    fireEvent.keyDown(timeline, { key: 'o' });
    openDisplayCommands();
    fireEvent.click(screen.getByRole('menuitem', { name: '渲染入点到出点' }));

    await waitFor(() => expect(renderProjectPreview).toHaveBeenCalledWith(PROJECT.id, {
      encoder: 'auto',
      quality: 70,
      range_start_seconds: 0,
      range_end_seconds: 5,
    }));
  }, 30_000);

  it('projects ready previews into Program, marks revision drift stale and clears managed previews', async () => {
    const record: ExportJobRecord = {
      kind: 'project_preview',
      job: {
        id: '00000000-0000-4000-8000-000000000600',
        project_id: PROJECT.id,
        project_revision: PROJECT.revision,
        range_start_seconds: 0,
        range_end_seconds: 5,
        status: 'completed',
        progress: 1,
        output_path: 'C:/previews/preview.mp4',
        error: null,
        error_code: null,
        created_at: '2026-09-02T00:00:00Z',
        updated_at: '2026-09-02T00:00:01Z',
      },
    };
    const clearProjectRenderPreviews = vi.fn(() => Promise.resolve({ removed: 1, cancellation_requested: 0 }));
    const first = renderWorkspace({
      listProjectRenderPreviews: vi.fn(() => Promise.resolve([record])),
      clearProjectRenderPreviews,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const rendered = await screen.findByLabelText('已渲染时间轴预览');
    expect(rendered.getAttribute('src')).toContain(`/outputs/export/${record.job.id}/stream`);
    expect(document.querySelector('[data-render-preview-state="ready"]')).toBeTruthy();
    openDisplayCommands();
    fireEvent.click(screen.getByRole('menuitem', { name: '删除预览文件' }));
    const clearDialog = await screen.findByRole('dialog', { name: '删除已渲染预览文件？' });
    fireEvent.click(within(clearDialog).getByRole('button', { name: '删除预览文件' }));
    await waitFor(() => expect(clearProjectRenderPreviews).toHaveBeenCalledWith(PROJECT.id));
    first.unmount();

    renderWorkspace({
      project: { ...PROJECT, revision: PROJECT.revision + 1 },
      listProjectRenderPreviews: vi.fn(() => Promise.resolve([record])),
    });
    await waitFor(() => expect(document.querySelector('[data-render-preview-state="stale"]')).toBeTruthy());
    expect(screen.queryByLabelText('已渲染时间轴预览')).toBeNull();
  });

  it('creates a nested sequence from consecutive Story clips through the dedicated atomic route', async () => {
    const createNestedSequence = vi.fn(() => new Promise(() => undefined));
    renderWorkspace({ createNestedSequence });
    fireEvent.click(await screen.findByRole('button', { name: /A 5\.0s · 未录制/u }));
    fireEvent.click(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }), { ctrlKey: true });
    runTimelineCommand('从所选片段创建嵌套序列…');
    const dialog = await screen.findByRole('dialog', { name: '创建嵌套序列' });
    fireEvent.change(within(dialog).getByLabelText('序列名称'), { target: { value: 'Action core' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '创建并打开' }));

    await waitFor(() => expect(createNestedSequence).toHaveBeenCalledWith(PROJECT.id, {
      base_revision: PROJECT.revision,
      name: 'Action core',
      clip_ids: [CLIP_A, CLIP_B],
    }));
  });

  it('opens a nested sequence by double-click, restores Sequence Tabs and previews its rendered child', async () => {
    const nestedId = '00000000-0000-4000-8000-000000000620';
    const nestedClipId = '00000000-0000-4000-8000-000000000621';
    const previewId = '00000000-0000-4000-8000-000000000622';
    const nestedClip: TimelineClip = {
      ...clip(nestedClipId, 'Action core'),
      material: { kind: 'sequence', project_id: nestedId, project_revision: 1, media_duration_seconds: 5 },
      metadata: { nested_sequence: true },
    };
    const parent: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 5,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID ? { ...track, clips: [nestedClip] } : track),
      },
    };
    const nested: Project = {
      ...PROJECT,
      id: nestedId,
      name: 'Action core',
      revision: 1,
      document: { ...PROJECT.document, duration_seconds: 5, tracks: [PROJECT.document.tracks[0]!] },
    };
    globalThis.localStorage.setItem('vibe-cs:sequence-tabs:v1', JSON.stringify([parent.id, nested.id]));
    const getProject = vi.fn((id: string) => Promise.resolve(id === nested.id ? nested : parent));
    renderWorkspace({
      project: parent,
      getProject,
      listProjects: vi.fn(() => Promise.resolve([parent, nested])),
      listNestedSequenceMedia: vi.fn(() => Promise.resolve([{
        clip_id: nestedClipId,
        project_id: nestedId,
        expected_revision: 1,
        current_revision: 1,
        status: 'ready',
        preview_job_id: previewId,
      }])),
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByRole('navigation', { name: '打开的序列' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Action core' })).toBeTruthy();
    expect((await screen.findByLabelText('Action core 视频预览')).getAttribute('src')).toContain(`/outputs/export/${previewId}/stream`);
    fireEvent.doubleClick(screen.getByRole('button', { name: /Action core 5\.0s · 已录制/u }));
    await waitFor(() => expect(getProject).toHaveBeenCalledWith(nestedId, expect.anything()));
  });

  it('refreshes a stale nested sequence through the visible Timeline command', async () => {
    const nestedId = '00000000-0000-4000-8000-000000000630';
    const nestedClipId = '00000000-0000-4000-8000-000000000631';
    const nestedClip: TimelineClip = {
      ...clip(nestedClipId, 'Nested stale'),
      material: { kind: 'sequence', project_id: nestedId, project_revision: 1, media_duration_seconds: 5 },
    };
    const parent: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 5,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID ? { ...track, clips: [nestedClip] } : track),
      },
    };
    const refreshNestedSequence = vi.fn(() => new Promise(() => undefined));
    renderWorkspace({
      project: parent,
      refreshNestedSequence,
      listNestedSequenceMedia: vi.fn(() => Promise.resolve([{
        clip_id: nestedClipId,
        project_id: nestedId,
        expected_revision: 1,
        current_revision: 2,
        status: 'stale',
        preview_job_id: null,
      }])),
    });

    fireEvent.click(await screen.findByRole('button', { name: /Nested stale 5\.0s · 已录制/u }));
    runTimelineCommand('刷新所选嵌套序列');
    await waitFor(() => expect(refreshNestedSequence).toHaveBeenCalledWith(parent.id, nestedClipId, parent.revision));
  });

  it('removes a non-Story track with a real Project operation', async () => {
    const removePatch = vi.fn();
    renderWorkspace({ applyProjectPatch: removePatch });

    await screen.findByRole('button', { name: '轨道操作 Music' });
    runTrackCommand('Music', '删除轨道');

    await waitFor(() => expect(removePatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'remove_track', track_id: '00000000-0000-4000-8000-000000000013' }],
    })));
  });

  it('renames a canonical track inline with one replace-track operation', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: '重命名轨道 Music' }));
    const name = screen.getByRole('textbox', { name: '轨道名称' });
    fireEvent.change(name, { target: { value: 'Music Bed' } });
    fireEvent.keyDown(name, { key: 'Enter' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track',
        track_id: '00000000-0000-4000-8000-000000000013',
        track: expect.objectContaining({ id: '00000000-0000-4000-8000-000000000013', name: 'Music Bed' }),
      }],
    })));
  });

  it('keeps lock and remove controls available on text tracks', async () => {
    const textTrackId = '00000000-0000-4000-8000-000000000014';
    const removePatch = vi.fn();
    renderWorkspace({
      applyProjectPatch: removePatch,
      project: {
        ...PROJECT,
        document: {
          ...PROJECT.document,
          tracks: [...PROJECT.document.tracks, {
            id: textTrackId,
            name: 'Notes',
            kind: 'text',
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
      },
    });

    expect((await screen.findAllByRole('button', { name: '切换轨道锁定' })).length).toBeGreaterThan(3);
    runTrackCommand('Notes', '删除轨道');
    await waitFor(() => expect(removePatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'remove_track', track_id: textTrackId }],
    })));
  });

});
