import { act, cleanup, fireEvent, screen, within } from '@testing-library/react';
import { useCallback, useState } from 'react';
import { expect, it, vi } from 'vitest';
import { renderInteractive } from '../../test/render';
import { NativeShellProvider, unavailableNativeShell, type NativeShell } from '../../data/nativeShell';
import * as dialogModule from '../../shared/desktop/dialog';
import { ProjectMediaWorkspace, type ProjectMediaWorkspaceProps } from './ProjectMediaWorkspace';
import { timelineClipFromMediaAsset } from './timelineEditing';
import type { MediaAsset, TimelineClip, TimelineTrack } from '../../shared/desktop/dto';

const ASSET: MediaAsset = {
  id: 'asset-a', project_id: 'project-a', path: 'C:/fake/media.mp4', name: 'Reusable source',
  kind: 'video', duration_seconds: 10, width: 1920, height: 1080, file_size: 100,
  has_audio: true, proxy_path: null, proxy_status: {status: 'not_requested'}, waveform: null,
  metadata_status: {status: 'ready'}, markers: [], created_at: '2026-09-05T00:00:00Z',
};

const TEST_SHELL = { ...unavailableNativeShell, mediaSrc: (path: string) => path };

it('keeps a rejected media URL out of image markup while preserving the source identity', () => {
  const image = { ...ASSET, kind: 'image', name: 'Opening title', has_audio: false };
  renderInteractive(<WorkspaceHarness {...panelProps({ assets: [image] })} shell={unavailableNativeShell} />);
  fireEvent.click(screen.getByRole('option', { name: '选择素材 Opening title' }));
  openSourcePreview();
  const source = screen.getByRole('region', { name: '源预览' });
  expect(source.querySelector('img')).toBeNull();
  expect(source.textContent).toContain('Opening title');
});

it('retains the material icon when a thumbnail fails and restores it after a successful load', () => {
  const view = renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET] })} />);
  fireEvent.click(screen.getByRole('radio', { name: '图标视图' }));
  const option = screen.getByRole('option', { name: '选择素材 Reusable source' });
  const image = option.querySelector('img')!;
  expect(image).not.toBeNull();
  fireEvent.error(image);
  expect(image.style.visibility).toBe('hidden');
  expect(option.querySelector('svg')).not.toBeNull();
  expect(view.getByRole('option', { name: '选择素材 Reusable source' })).toBe(option);
  fireEvent.load(image);
  expect(image.style.visibility).toBe('visible');
});

it('keeps a used source reusable for a second In/Out edit without duplicating its library item', () => {
  const asset = ASSET;
  const onInsert = vi.fn();
  const onOverwrite = vi.fn();
  const props = panelProps({assets: [asset], onInsert, onOverwrite});
  renderInteractive(<WorkspaceHarness {...props} />);
  fireEvent.click(screen.getByRole('option', {name: '选择素材 Reusable source'}));
  openSourcePreview();
  expect(screen.getByRole<HTMLButtonElement>('button', {name: '在播放头插入 Reusable source'}).disabled).toBe(false);
  fireEvent.keyDown(window, {key: ','});
  expect(onInsert).toHaveBeenCalledTimes(1);
  cleanup();
  onInsert.mockClear();
  const track: TimelineTrack = {id: 'story', name: 'Story', kind: 'video', order: 0,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
    clips: [timelineClipFromMediaAsset(asset, 'placed-a')]};
  renderInteractive(<WorkspaceHarness {...props} timelineTracks={[track]} />);
  fireEvent.click(screen.getByRole('option', {name: '选择素材 Reusable source'}));
  openSourcePreview();
  expect(screen.getAllByRole('option', {name: '选择素材 Reusable source'})).toHaveLength(1);
  expect(screen.queryByRole('button', {name: '从项目移除素材 Reusable source'})).toBeNull();
  expect(screen.getByRole<HTMLButtonElement>('button', {name: '在播放头插入 Reusable source'}).disabled).toBe(false);
  expect(screen.getByRole('option', {name: '选择素材 Reusable source'}).draggable).toBe(true);
  fireEvent.change(screen.getByRole('slider', {name: '源素材播放头'}), {target: {value: 6}});
  fireEvent.click(screen.getByRole('button', {name: '标记源入点'}));
  fireEvent.change(screen.getByRole('slider', {name: '源素材播放头'}), {target: {value: 9 - 1 / 60}});
  fireEvent.click(screen.getByRole('button', {name: '标记源出点'}));
  fireEvent.keyDown(window, {key: ','});
  fireEvent.keyDown(window, {key: '.'});
  expect(onInsert).toHaveBeenCalledExactlyOnceWith(asset, {sourceIn: 6, sourceOut: 9}, {video: true, audio: true});
  expect(onOverwrite).toHaveBeenCalledExactlyOnceWith(asset, {sourceIn: 6, sourceOut: 9}, {video: true, audio: true});
  cleanup();
  onInsert.mockClear();
  renderInteractive(<WorkspaceHarness {...props} timelineTracks={[track]} readOnly />);
  fireEvent.click(screen.getByRole('option', {name: '选择素材 Reusable source'}));
  openSourcePreview();
  expect(screen.getByRole<HTMLButtonElement>('button', {name: '在播放头插入 Reusable source'}).disabled).toBe(true);
  fireEvent.keyDown(window, {key: ','});
  expect(onInsert).not.toHaveBeenCalled();
});

it('keeps same-round source evidence in descriptions and the selected source monitor while filtering', () => {
  const first: TimelineClip = {
    ...timelineClipFromMediaAsset(ASSET, 'moment-a', {sourceIn: 0, sourceOut: 6}),
    name: 'Mirage R1 · s1mple',
    material: {kind: 'planned'},
    capture_intent: {
      demo_id: 'demo-a', highlight_id: null, player_id: 'player-a',
      start_tick: 10_000, end_tick: 10_384, pre_roll_seconds: 0, post_roll_seconds: 0,
      victim_pov: false, camera_keys: [], camera_style: 'pov', presentation: null,
    },
  };
  const second: TimelineClip = {
    ...first, id: 'moment-b',
    placement: {...first.placement, start: 6},
    capture_intent: {...first.capture_intent!, start_tick: 10_512, end_tick: 10_896},
  };
  const track = storyTrack([first, second]);
  const props = panelProps({timelineTracks: [track]});
  const {rerender} = renderInteractive(<WorkspaceHarness {...props} />);
  const firstOption = screen.getByRole('option', {name: '选择素材 Mirage R1 · s1mple', description: /时间线 00:00.000–00:06.000$/u});
  expect(firstOption.textContent).not.toContain('Demo tick');
  expect(firstOption.textContent).not.toContain('未录制');
  expect(firstOption.querySelector('[data-media-disambiguator]')?.textContent).toBe('00:00–00:06');
  expect(firstOption.getAttribute('aria-description')).toBe('时间线 00:00.000–00:06.000 · 未录制');
  const secondOption = screen.getByRole('option', {name: '选择素材 Mirage R1 · s1mple', description: /时间线 00:06.000–00:12.000$/u});
  expect(secondOption.textContent).not.toContain('Demo tick');
  expect(secondOption.querySelector('[data-media-disambiguator]')?.textContent).toBe('00:06–00:12');
  expect(secondOption.getAttribute('aria-description')).toBe('时间线 00:06.000–00:12.000 · 未录制');
  fireEvent.click(secondOption);
  expect(props.onSelectTimelineClip).toHaveBeenCalledExactlyOnceWith('moment-b', 6);
  openSourcePreview();
  expect(within(screen.getByRole('region', {name: '源预览'})).getByText('时间线 00:06.000–00:12.000')).toBeTruthy();
  expect(screen.queryByRole('button', {name: '录制片段 Mirage R1 · s1mple'})).toBeNull();
  fireEvent.click(screen.getByRole('button', {name: '在节目监视器预览 Mirage R1 · s1mple'}));
  expect(props.onSelectTimelineClip).toHaveBeenCalledTimes(2);
  expect(props.onSelectTimelineClip).toHaveBeenLastCalledWith('moment-b', 6);

  fireEvent.click(screen.getByRole('radio', {name: '图标视图'}));
  expect(screen.getByRole('option', {name: '选择素材 Mirage R1 · s1mple', description: /时间线 00:06.000–00:12.000$/u}).getAttribute('aria-description')).toBe('时间线 00:06.000–00:12.000 · 未录制');
  const recorded = {...second, material: {kind: 'asset' as const, asset_id: ASSET.id, media_duration_seconds: 10}};
  rerender(<WorkspaceHarness {...props} assets={[ASSET]} timelineTracks={[storyTrack([first, recorded])]} />);
  fireEvent.change(screen.getByRole('combobox', {name: '筛选素材状态'}), {target: {value: 'recorded'}});
  expect(screen.getAllByRole('option', {name: '选择素材 Mirage R1 · s1mple'})).toHaveLength(1);
  expect(screen.getByRole('option', {name: '选择素材 Mirage R1 · s1mple', description: /时间线 00:06.000–00:12.000$/u}).getAttribute('aria-description')).toBe('时间线 00:06.000–00:12.000 · 已录制');
});

it('browses planned and cached Demo clips first and previews unrecorded ones in the Program Monitor', () => {
  const intent = {
    demo_id: 'demo-a', highlight_id: null, player_id: 'player-a',
    start_tick: 10_000, end_tick: 10_384, pre_roll_seconds: 0, post_roll_seconds: 0,
    victim_pov: false, camera_keys: [], camera_style: 'pov' as const, presentation: null,
  };
  const planned: TimelineClip = {
    ...timelineClipFromMediaAsset(ASSET, 'demo-planned', {sourceIn: 0, sourceOut: 4}),
    name: 'Planned opener', material: {kind: 'planned'}, capture_intent: intent,
  };
  const cached: TimelineClip = {
    ...timelineClipFromMediaAsset(ASSET, 'demo-cached', {sourceIn: 0, sourceOut: 4}),
    name: 'Cached ace', capture_intent: {...intent, start_tick: 20_000, end_tick: 20_384},
    placement: {...planned.placement, start: 4},
  };
  const imported: MediaAsset = {...ASSET, id: 'asset-b', name: 'Crowd b-roll', path: 'C:/fake/crowd.mp4'};
  const props = panelProps({assets: [ASSET, imported], timelineTracks: [storyTrack([planned, cached])]});
  renderInteractive(<WorkspaceHarness {...props} />);
  const groups = within(screen.getByRole('listbox', {name: '项目素材列表'})).getAllByRole('group').map((group) => group.getAttribute('aria-label'));
  expect(groups[0]).toBe('Demo 片段');
  expect(within(screen.getByRole('group', {name: 'Demo 片段'})).getAllByRole('option').map((option) => option.getAttribute('aria-label')))
    .toEqual(['选择素材 Planned opener', '选择素材 Cached ace']);
  expect(within(screen.getByRole('group', {name: '导入素材'})).getByRole('option', {name: '选择素材 Crowd b-roll'})).toBeTruthy();

  fireEvent.keyDown(screen.getByRole('button', {name: 'Planned opener 的更多操作'}), {key: 'Enter'});
  expect(screen.queryByRole('menuitem', {name: /录制/u})).toBeNull();
  fireEvent.click(screen.getByRole('menuitem', {name: '在节目监视器预览'}));
  expect(props.onSelectTimelineClip).toHaveBeenCalledExactlyOnceWith('demo-planned', 0);
  expect(screen.getByRole('option', {name: '选择素材 Planned opener'}).getAttribute('aria-selected')).toBe('true');

  openSourcePreview();
  const source = screen.getByRole('region', {name: '源预览'});
  expect(within(source).getByText('3D 预演')).toBeTruthy();
  expect(within(source).getByRole<HTMLButtonElement>('button', {name: '播放源素材'}).disabled).toBe(true);
  expect(within(source).queryByRole('button', {name: /录制/u})).toBeNull();
  fireEvent.click(within(source).getByRole('button', {name: '在节目监视器预览'}));
  expect(props.onSelectTimelineClip).toHaveBeenCalledTimes(2);
  expect(props.onSelectTimelineClip).toHaveBeenLastCalledWith('demo-planned', 0);
  fireEvent.click(within(source).getByRole('button', {name: '在节目监视器预览 Planned opener'}));
  expect(props.onSelectTimelineClip).toHaveBeenCalledTimes(3);

  fireEvent.click(screen.getByRole('option', {name: '选择素材 Cached ace'}));
  expect(props.onSelectTimelineClip).toHaveBeenCalledTimes(4);
  expect(props.onSelectTimelineClip).toHaveBeenLastCalledWith('demo-cached', 4);
  expect(within(source).queryByText('3D 预演')).toBeNull();
  expect(within(source).queryByRole('button', {name: '在节目监视器预览 Cached ace'})).toBeNull();
  expect(source.querySelector('[data-source-preview-asset-id="asset-a"]')).not.toBeNull();
});

it('shows real source In/Out for repeated imported footage and inserts the chosen range', () => {
  const first = timelineClipFromMediaAsset(ASSET, 'opening', {sourceIn: 1.25, sourceOut: 3.75});
  const second = timelineClipFromMediaAsset(ASSET, 'ending', {sourceIn: 7, sourceOut: 9.5});
  const props = panelProps({assets: [ASSET], timelineTracks: [storyTrack([first, second])]});
  renderInteractive(<WorkspaceHarness {...props} />);
  const selected = screen.getByRole('option', {name: '选择素材 Reusable source', description: /源 00:07.000–00:09.500$/u});
  expect(selected.textContent).not.toContain('00:07.000');
  expect(selected.getAttribute('aria-description')).toBe('源 00:07.000–00:09.500 · 已录制');
  expect(screen.getByRole('option', {name: '选择素材 Reusable source', description: /源 00:01.250–00:03.750$/u}).getAttribute('aria-description')).toBe('源 00:01.250–00:03.750 · 已录制');
  fireEvent.click(selected);
  openSourcePreview();
  expect(within(screen.getByRole('region', {name: '源预览'})).getByText('入点 00:07.000 · 出点 00:09.500')).toBeTruthy();
  fireEvent.keyDown(window, {key: ','});
  expect(props.onInsert).toHaveBeenCalledExactlyOnceWith(ASSET, {sourceIn: 7, sourceOut: 9.5}, {video: true, audio: true});
});

it('uses actual file paths to distinguish imports with the same basename', () => {
  const first = {...ASSET, name: 'clip.mp4', path: 'C:/match-a/clip.mp4'};
  const second = {...first, id: 'asset-b', path: 'C:/match-b/clip.mp4'};
  const props = panelProps({assets: [first, second]});
  renderInteractive(<WorkspaceHarness {...props} />);
  const option = screen.getByRole('option', {name: '选择素材 clip.mp4', description: /C:\/match-b\/clip.mp4$/u});
  expect(option.textContent).not.toContain('C:/match-b/clip.mp4');
  expect(option.getAttribute('aria-description')).toBe('C:/match-b/clip.mp4 · 导入');
  fireEvent.click(option);
  openSourcePreview();
  expect(within(screen.getByRole('region', {name: '源预览'})).getByText('C:/match-b/clip.mp4')).toBeTruthy();
  fireEvent.keyDown(window, {key: ','});
  expect(props.onInsert).toHaveBeenCalledExactlyOnceWith(second, {sourceIn: 0, sourceOut: 10}, {video: true, audio: true});
});

it('opens the source monitor only on request and preserves the source edit when the project panel disappears', () => {
  const props = panelProps({assets: [ASSET]});
  const {rerender} = renderInteractive(<WorkspaceHarness {...props} />);
  expect(screen.getByRole<HTMLButtonElement>('button', {name: '检查源片段'}).disabled).toBe(true);
  fireEvent.click(screen.getByRole('option', {name: '选择素材 Reusable source'}));
  expect(props.onShowSource).not.toHaveBeenCalled();
  expect(screen.queryByRole('region', {name: '源预览'})).toBeNull();
  openSourcePreview();
  expect(props.onShowSource).toHaveBeenCalledTimes(1);
  const source = screen.getByRole('region', {name: '源预览'});
  const media = source.querySelector('video')!;
  expect(media).not.toBeNull();
  const pause = vi.spyOn(media, 'pause').mockImplementation(() => {});
  fireEvent.change(within(source).getByRole('slider', {name: '源素材播放头'}), {target: {value: 3}});
  fireEvent.click(within(source).getByRole('button', {name: '标记源入点'}));

  rerender(<WorkspaceHarness {...props} projectVisible={false} />);
  expect(screen.queryByRole('region', {name: '项目素材'})).toBeNull();
  expect(screen.getByRole('region', {name: '源预览'}).querySelector('video')).toBe(media);
  fireEvent.click(screen.getByRole('button', {name: '显示成片监视器'}));
  expect(pause).toHaveBeenCalledOnce();
  expect(screen.queryByRole('region', {name: '源预览'})).toBeNull();
  fireEvent.click(screen.getByRole('button', {name: '显示源监视器'}));
  expect(screen.getByRole('region', {name: '源预览'}).querySelector('video')).toBe(media);
  expect(screen.getByText('入点 00:03.000 · 出点 00:10.000')).toBeTruthy();
  fireEvent.click(screen.getByRole('button', {name: '在播放头插入 Reusable source'}));
  expect(props.onInsert).toHaveBeenCalledExactlyOnceWith(ASSET, {sourceIn: 3, sourceOut: 10}, {video: true, audio: true});
});

it('pauses a hidden source monitor and ignores playback completion after its Dock tab is hidden', async () => {
  const props = panelProps({assets: [ASSET]});
  renderInteractive(<WorkspaceHarness {...props} />);
  fireEvent.click(screen.getByRole('option', {name: '选择素材 Reusable source'}));
  openSourcePreview();
  const media = screen.getByRole('region', {name: '源预览'}).querySelector('video')!;
  let paused = true;
  let finishPlay = () => {};
  Object.defineProperty(media, 'paused', {configurable: true, get: () => paused});
  const play = vi.spyOn(media, 'play').mockImplementation(() => {
    paused = false;
    return new Promise<void>((resolve) => { finishPlay = resolve; });
  });
  const pause = vi.spyOn(media, 'pause').mockImplementation(() => { paused = true; });
  fireEvent.click(screen.getByRole('button', {name: '播放源素材'}));
  expect(play).toHaveBeenCalledOnce();
  expect(paused).toBe(false);
  fireEvent.click(screen.getByRole('button', {name: '显示成片监视器'}));
  expect(pause).toHaveBeenCalledOnce();
  expect(paused).toBe(true);
  await act(async () => { finishPlay(); });
  expect(pause).toHaveBeenCalledTimes(2);
  fireEvent.click(screen.getByRole('button', {name: '显示源监视器'}));
  expect(screen.getByRole('button', {name: '播放源素材'})).toBeTruthy();
  expect(screen.getByRole('region', {name: '源预览'}).querySelector('video')).toBe(media);
});

it('opens the selected source frame from the explicit timeline match-frame command', () => {
  const clip = timelineClipFromMediaAsset(ASSET, 'placed-source');
  const props = panelProps({assets: [ASSET], timelineTracks: [storyTrack([clip])], matchedSourceFrame: {clipId: clip.id, sourceTime: 4.5}});
  renderInteractive(<WorkspaceHarness {...props} />);
  expect(props.onShowSource).toHaveBeenCalledOnce();
  expect(within(screen.getByRole('region', {name: '源预览'})).getByRole<HTMLInputElement>('slider', {name: '源素材播放头'}).value).toBe('4.5');
  expect(screen.getByRole('option', {name: '选择素材 Reusable source'}).getAttribute('aria-selected')).toBe('true');
});

it('quick-filters the media library by type, sorts by name and regroups by type without losing selection', () => {
  const audio: MediaAsset = { ...ASSET, id: 'asset-b', kind: 'audio', name: 'Ambient bed', path: 'C:/fake/bed.wav' };
  renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET, audio] })} />);
  const optionNames = () => within(screen.getByRole('listbox', { name: '项目素材列表' })).getAllByRole('option').map((option) => option.getAttribute('aria-label'));
  expect(optionNames()).toEqual(['选择素材 Reusable source', '选择素材 Ambient bed']);

  const typeFilters = screen.getByRole('group', { name: '按类型筛选素材' });
  fireEvent.click(within(typeFilters).getByRole('button', { name: /^音频/u }));
  expect(within(typeFilters).getByRole('button', { name: /^音频/u }).getAttribute('aria-pressed')).toBe('true');
  expect(optionNames()).toEqual(['选择素材 Ambient bed']);

  fireEvent.click(within(typeFilters).getByRole('button', { name: /^全部/u }));
  fireEvent.click(screen.getByRole('button', { name: '分组与排序' }));
  fireEvent.change(screen.getByRole('combobox', { name: '素材排序' }), { target: { value: 'name' } });
  expect(optionNames()).toEqual(['选择素材 Ambient bed', '选择素材 Reusable source']);

  fireEvent.click(screen.getByRole('option', { name: '选择素材 Reusable source' }));
  fireEvent.change(screen.getByRole('combobox', { name: '素材分组方式' }), { target: { value: 'kind' } });
  expect(within(screen.getByRole('group', { name: '视频' })).getByRole('option', { name: '选择素材 Reusable source' }).getAttribute('aria-selected')).toBe('true');
  expect(within(screen.getByRole('group', { name: '音频' })).getByRole('option', { name: '选择素材 Ambient bed' })).toBeTruthy();
  expect(screen.getByRole('option', { name: '选择素材 Reusable source' }).draggable).toBe(true);
});

it('shows a filtered empty state that clears the quick type filter', () => {
  renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET] })} />);
  fireEvent.click(screen.getByRole('button', { name: /^图片/u }));
  expect(screen.queryByRole('option', { name: '选择素材 Reusable source' })).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: '清空筛选' }));
  expect(screen.getByRole('option', { name: '选择素材 Reusable source' })).toBeTruthy();
});

it('hover-scrubs real video thumbnails in the icon view and clears the scrub on leave', () => {
  renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET] })} />);
  fireEvent.click(screen.getByRole('radio', { name: '图标视图' }));
  const option = screen.getByRole('option', { name: '选择素材 Reusable source' });
  const scrub = option.querySelector<HTMLElement>('[data-media-hover-scrub]')!;
  expect(scrub).not.toBeNull();
  const restingSrc = option.querySelector('img')!.getAttribute('src');
  vi.spyOn(scrub, 'getBoundingClientRect').mockReturnValue({ left: 0, top: 0, width: 100, height: 56, right: 100, bottom: 56, x: 0, y: 0, toJSON: () => ({}) });
  fireEvent.pointerMove(scrub, { clientX: 60 });
  expect(option.querySelector('[data-media-scrub-progress]')).not.toBeNull();
  expect(option.querySelector('img')!.getAttribute('src')).not.toBe(restingSrc);
  fireEvent.pointerLeave(scrub);
  expect(option.querySelector('[data-media-scrub-progress]')).toBeNull();
  expect(option.querySelector('img')!.getAttribute('src')).toBe(restingSrc);
});

it('keeps superseded managed recording takes out of Imported Media while preserving user imports', () => {
  const activeTake: MediaAsset = {
    ...ASSET,
    id: 'take-current',
    name: 'NiKo · R9',
    path: 'C:/Users/demo/AppData/Roaming/app.vibecs.desktop/recordings/take-current.mp4',
  };
  const oldTake: MediaAsset = {
    ...ASSET,
    id: 'take-old-1',
    name: 'NiKo · R9',
    path: 'C:/Users/demo/AppData/Roaming/app.vibecs.desktop/recordings/take-old-1.mp4',
  };
  const userImport: MediaAsset = {
    ...ASSET,
    id: 'user-broll',
    name: 'Crowd b-roll',
    path: 'C:/Users/demo/Videos/crowd.mp4',
  };
  const userRecordingsFolderImport: MediaAsset = {
    ...ASSET,
    id: 'user-recordings-folder',
    name: 'ShadowPlay clip',
    path: 'D:/CS2/recordings/shadowplay.mp4',
  };
  const demoClip: TimelineClip = {
    ...timelineClipFromMediaAsset(activeTake, 'demo-r9', { sourceIn: 0, sourceOut: 3 }),
    name: 'NiKo · R9',
    capture_intent: {
      demo_id: 'demo-a', highlight_id: null, player_id: 'player-a',
      start_tick: 10_000, end_tick: 10_192, pre_roll_seconds: 0, post_roll_seconds: 0,
      victim_pov: false, camera_keys: [], camera_style: 'pov', presentation: null,
    },
  };
  renderInteractive(
    <WorkspaceHarness {...panelProps({ assets: [activeTake, oldTake, userImport, userRecordingsFolderImport], timelineTracks: [storyTrack([demoClip])] })} />,
  );
  const demoGroup = screen.getByRole('group', { name: 'Demo 片段' });
  expect(within(demoGroup).getAllByRole('option')).toHaveLength(1);
  const importedGroup = screen.getByRole('group', { name: '导入素材' });
  expect(within(importedGroup).getAllByRole('option').map((el) => el.getAttribute('aria-label'))).toEqual([
    '选择素材 Crowd b-roll',
    '选择素材 ShadowPlay clip',
  ]);
  // Filter bar keeps the sort/group toggle visible alongside all 4 type pills.
  expect(screen.getByRole('button', { name: '分组与排序' })).toBeTruthy();
  expect(within(screen.getByRole('group', { name: '按类型筛选素材' })).getAllByRole('button')).toHaveLength(4);
});

it('highlights ProjectMediaBrowser on OS file drag and invokes onImportPaths on drop while ignoring internal drags', () => {
  const onImportPaths = vi.fn();
  renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET], onImportPaths })} />);
  const browser = screen.getByRole('region', { name: '项目素材' });

  // Internal project media drags must not trigger the OS file drop overlay.
  const internalTransfer = {
    types: ['application/x-vibe-cs-media-asset', 'Files'],
    files: [],
    dropEffect: 'none',
    getData: () => '',
  };
  fireEvent.dragEnter(browser, { dataTransfer: internalTransfer });
  expect(browser.querySelector('[data-os-file-drop-overlay]')).toBeNull();

  // External OS file drag shows the drop highlight overlay and imports dropped paths.
  const droppedFile = Object.assign(new File(['demo'], 'highlight.mp4', { type: 'video/mp4' }), {
    path: 'C:/Clips/highlight.mp4',
  });
  const externalTransfer = {
    types: ['Files'],
    files: [droppedFile],
    dropEffect: 'none',
    getData: (format: string) => (format === 'text/uri-list' ? 'file:///C:/Clips/music.wav\r\n' : ''),
  };
  fireEvent.dragEnter(browser, { dataTransfer: externalTransfer });
  expect(browser.getAttribute('data-os-file-drop-active')).toBe('true');
  expect(browser.querySelector('[data-os-file-drop-overlay]')?.textContent).toContain('释放以导入本地素材');

  fireEvent.drop(browser, { dataTransfer: externalTransfer });
  expect(browser.getAttribute('data-os-file-drop-active')).toBeNull();
  expect(onImportPaths).toHaveBeenCalledExactlyOnceWith(['C:/Clips/highlight.mp4', 'C:/Clips/music.wav']);
});

it('uses DPR-scaled physical coordinates for Tauri OS file drop hit-testing without false positives on HiDPI displays', async () => {
  let emitDragDrop: ((event: dialogModule.LocalFileDragDropEvent) => void) | null = null;
  const subscribeSpy = vi.spyOn(dialogModule, 'subscribeLocalFileDragDrop').mockImplementation(async (listener) => {
    emitDragDrop = listener;
    return () => { emitDragDrop = null; };
  });
  const originalDpr = window.devicePixelRatio;
  Object.defineProperty(window, 'devicePixelRatio', { configurable: true, value: 2 });
  const onImportPaths = vi.fn();
  try {
    renderInteractive(<WorkspaceHarness {...panelProps({ assets: [ASSET], onImportPaths })} />);
    const browser = screen.getByRole('region', { name: '项目素材' });
    vi.spyOn(browser, 'getBoundingClientRect').mockReturnValue({
      left: 200, right: 400, top: 100, bottom: 500, width: 200, height: 400, x: 200, y: 100, toJSON: () => ({}),
    });
    await act(async () => { await Promise.resolve(); });
    expect(emitDragDrop).not.toBeNull();

    // Physical (250, 200) at 2x DPR = CSS (125, 100), which is in an adjacent panel to the left of [200..400].
    act(() => {
      emitDragDrop!({ type: 'over', position: { x: 250, y: 200 } });
    });
    expect(browser.getAttribute('data-os-file-drop-active')).toBeNull();

    // Physical (500, 400) at 2x DPR = CSS (250, 200), inside [200..400] x [100..500].
    act(() => {
      emitDragDrop!({ type: 'enter', paths: ['D:/footage/clutch.mp4'], position: { x: 500, y: 400 } });
    });
    expect(browser.getAttribute('data-os-file-drop-active')).toBe('true');

    act(() => {
      emitDragDrop!({ type: 'drop', paths: ['D:/footage/clutch.mp4'], position: { x: 500, y: 400 } });
    });
    expect(browser.getAttribute('data-os-file-drop-active')).toBeNull();
    expect(onImportPaths).toHaveBeenCalledExactlyOnceWith(['D:/footage/clutch.mp4']);
  } finally {
    Object.defineProperty(window, 'devicePixelRatio', { configurable: true, value: originalDpr });
    subscribeSpy.mockRestore();
  }
});

function storyTrack(clips: TimelineClip[]): TimelineTrack {
  return {
    id: 'story', name: 'Story', kind: 'video', order: 0,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false, clips,
  };
}

function panelProps(overrides: Partial<HarnessProps>): HarnessProps {
  return {
    assets: [], timelineTracks: [], projectFps: 60, selectedTimelineClipId: null,
    matchedSourceFrame: null, pending: false, readOnly: false, busy: false,
    canEditAsset: () => true, sourcePatchTargets: () => ({video: 'Story', audio: 'Story'}),
    importAvailable: true, relinkAvailable: true, importing: false,
    onCreateFromDemo: vi.fn(), onSelectTimelineClip: vi.fn(),
    onImport: vi.fn(), onInsert: vi.fn(), onOverwrite: vi.fn(), canReplace: () => true,
    onReplace: vi.fn(), onRelink: vi.fn(), onDelete: vi.fn(), onReplaceAssetMarkers: vi.fn(),
    proxiesEnabled: false, generatingProxyAssetId: null, proxyCleanupBusy: false,
    sequenceMarkerCount: 0, onGenerateProxy: vi.fn(), onToggleProxies: vi.fn(),
    onCleanupProxies: vi.fn(), onAutomateToSequence: vi.fn(), onCreateMulticam: vi.fn(),
    onShowSource: vi.fn(),
    ...overrides,
  };
}

function openSourcePreview() {
  fireEvent.click(screen.getByRole('button', {name: '检查源片段'}));
}

type HarnessProps = Omit<ProjectMediaWorkspaceProps, 'children' | 'sourceActive'> & {readonly projectVisible?: boolean; readonly shell?: NativeShell};

function WorkspaceHarness({projectVisible = true, shell = TEST_SHELL, onShowSource, ...props}: HarnessProps) {
  const [sourceActive, setSourceActive] = useState(false);
  const showSource = useCallback(() => {
    onShowSource();
    setSourceActive(true);
  }, [onShowSource]);
  return <NativeShellProvider shell={shell}><ProjectMediaWorkspace {...props} sourceActive={sourceActive} onShowSource={showSource}>
    {({project, source}) => <>
      <button onClick={() => setSourceActive(false)}>显示成片监视器</button>
      <button onClick={showSource}>显示源监视器</button>
      {projectVisible ? project : null}
      <div hidden={!sourceActive}>{source}</div>
    </>}
  </ProjectMediaWorkspace></NativeShellProvider>;
}
