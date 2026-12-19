import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import cameraFixture from '../../dev/fixtures/camera-preview';
import { PREVIEW_PROJECT } from '../../dev/projectFixtures';
import { DesktopClientProvider, type DesktopClient } from '../../data/desktopClient';
import { BASE_PIXELS_PER_SECOND } from '../../design/timeline/timeScale';
import type { TimelineClip } from '../../shared/desktop/dto';
import { renderInteractive } from '../../test/render';
import { CameraEditorProvider } from './CameraEditor';
import { ClipCaptureAndTextSection } from './clipInspector/ClipCaptureAndTextSection';
import { TimelineClipCell } from './timeline/TimelineClipCell';

function demoClip(style: 'pov' | 'free'): TimelineClip {
  const base = structuredClone(PREVIEW_PROJECT.document.tracks[0]!.clips[0]!);
  return {
    ...base,
    id: 'demo-clip-1',
    placement: { ...base.placement, start: 4, duration: 6, source_in: 0, source_out: 6 },
    capture_intent: {
      ...base.capture_intent!,
      start_tick: 1000,
      end_tick: 1384,
      pre_roll_seconds: 0,
      post_roll_seconds: 0,
      camera_style: style,
      camera_keys: style === 'free'
        ? [
            { tick: 1064, x: 10, y: 20, z: 30, yaw: 45, pitch: 0, roll: 0, fov: 90 },
            { tick: 1192, x: 40, y: 50, z: 60, yaw: 90, pitch: -5, roll: 0, fov: 85 },
          ]
        : [],
    },
  };
}

function mockClient(withSamples = true): DesktopClient {
  return {
    getProjectCameraPreview: vi.fn(async (projectId: string, clipId: string, revision: number) => ({
      ...cameraFixture,
      projectId,
      clipId,
      revision,
      preview: {
        ...cameraFixture.preview,
        startTick: 1000,
        endTick: 1384,
        tickRate: 64,
        plan: withSamples
          ? {
              samples: [
                { tick: 1000, position: [10, 20, 30], quaternion: [0, 0, 0, 1], fov: 90 },
                { tick: 1384, position: [20, 30, 40], quaternion: [0, 0, 0, 1], fov: 90 },
              ],
            }
          : null,
      },
    })),
  } as unknown as DesktopClient;
}

describe('Interactive 3D camera markers and smooth free-camera activation', () => {
  it('renders clickable 3D camera markers even when playhead is outside the clip and seeks on click', async () => {
    const clip = demoClip('free');
    const onSeek = vi.fn();
    const onSelect = vi.fn();
    const noop = () => {};

    renderInteractive(
      <DesktopClientProvider client={mockClient(true)}>
        <CameraEditorProvider
          projectId="proj-1"
          revision={1}
          clip={clip}
          activeId="other-clip"
          disabled={false}
          time={0}
          replace={vi.fn()}
          seek={onSeek}
        >
          <TimelineClipCell
            clip={clip}
            kind="video"
            derivedAudio={false}
            selected={false}
            primary={false}
            selectedTransition={null}
            compactLabel={{ text: 'R1', ordinal: 1 }}
            displaySettings={{ names: true, thumbnailMode: 'none', waveforms: false, keyframes: true, repeatedFrames: false, throughEdits: false }}
            repeatedFrames={false}
            selectedEditPoint={null}
            deliveryState={undefined}
            sourceMarkers={[]}
            outOfSyncFrames={0}
            editTool="selection"
            storyTrack={true}
            storyClips={[clip]}
            selectedClipIds={new Set<string>()}
            canSlide={false}
            scale={{ zoom: 10, pixelsPerSecond: 10 * BASE_PIXELS_PER_SECOND }}
            fps={60}
            readOnly={false}
            razorEnabled={false}
            gainReadOnly={false}
            trackHeight={44}
            thumbnailWindowStartPx={0}
            thumbnailWindowEndPx={1000}
            localTime={0}
            change={null}
            snapPoints={[]}
            snapThresholdSeconds={0.1}
            scrollLeftRef={{ current: 0 }}
            onSelect={onSelect}
            onSelectTransition={noop}
            onSelectEditPoint={noop}
            onCrossTrackPreview={() => null}
            onMoveCrossTrack={() => false}
            onPromote={noop}
            onInspect={noop}
            onRestoreSync={noop}
            onSeek={onSeek}
            onSeekInto={noop}
            onRazor={noop}
            onTrackSelect={noop}
            onReplace={() => true}
            onSnapChange={noop}
            onDragAutoScroll={noop}
            onPreviewSlip={() => clip}
            onPreviewRipple={() => clip}
            onPreviewRateStretch={() => clip}
            onPreviewSlide={() => clip}
            onPreviewTransition={noop}
            onStopTransport={noop}
            onClearPreview={noop}
          />
        </CameraEditorProvider>
      </DesktopClientProvider>,
    );

    const marker = await screen.findByRole('button', { name: '机位关键帧 Tick 1192' });
    fireEvent.click(marker);
    expect(onSelect).toHaveBeenCalledOnce();
    // Tick 1192 = (1192 - 1000) / 64 = 3s into clip starting at 4s -> 7s timeline time.
    expect(onSeek).toHaveBeenCalledWith(7);
  });

  it('activates free camera smoothly from outside the clip by pausing, seeking to clip start, and seeding initial pose', async () => {
    const clip = demoClip('pov');
    const replace = vi.fn();
    const seek = vi.fn();
    const onPause = vi.fn();

    renderInteractive(
      <DesktopClientProvider client={mockClient(true)}>
        <CameraEditorProvider
          projectId="proj-1"
          revision={1}
          clip={clip}
          activeId="other-clip"
          disabled={true}
          playing={true}
          time={0}
          replace={replace}
          seek={seek}
          onPause={onPause}
        >
          <ClipCaptureAndTextSection
            clip={clip}
            readOnly={false}
            readOnlyReason={undefined}
            cameraPreview={null}
            commit={() => true}
            commitNumber={() => () => true}
          />
        </CameraEditorProvider>
      </DesktopClientProvider>,
    );

    const select = screen.getByRole<HTMLSelectElement>('combobox', { name: '运镜方式' });
    await waitFor(() => {
      const freeOption = select.querySelector<HTMLOptionElement>('option[value="free"]')!;
      expect(freeOption.disabled).toBe(false);
    });
    fireEvent.change(select, { target: { value: 'free' } });
    expect(onPause).toHaveBeenCalledOnce();
    expect(seek).toHaveBeenCalledWith(4);
    expect(replace).toHaveBeenCalledOnce();
    expect(replace.mock.calls[0]![0].capture_intent.camera_style).toBe('free');
    expect(replace.mock.calls[0]![0].capture_intent.camera_keys).toHaveLength(1);
  });

  it('shows a clear disabled reason and seek shortcut when free camera lacks an initial pose outside the clip', async () => {
    const clip = demoClip('pov');
    const seek = vi.fn();

    renderInteractive(
      <DesktopClientProvider client={mockClient(false)}>
        <CameraEditorProvider
          projectId="proj-1"
          revision={1}
          clip={clip}
          activeId="other-clip"
          disabled={false}
          time={0}
          replace={vi.fn()}
          seek={seek}
        >
          <ClipCaptureAndTextSection
            clip={clip}
            readOnly={false}
            readOnlyReason={undefined}
            cameraPreview={null}
            commit={() => true}
            commitNumber={() => () => true}
          />
        </CameraEditorProvider>
      </DesktopClientProvider>,
    );

    await screen.findByText('请先将播放头移到此片段内以获取初始机位');
    fireEvent.click(screen.getByRole('button', { name: '定位到片段' }));
    expect(seek).toHaveBeenCalledWith(4);
  });

  it('toggles free-camera path interpolation between linear and cubic and evaluates cubic poses live', async () => {
    const clip = demoClip('free');
    const replace = vi.fn();

    const { rerender } = renderInteractive(
      <DesktopClientProvider client={mockClient(true)}>
        <CameraEditorProvider
          projectId="proj-1"
          revision={1}
          clip={clip}
          activeId={clip.id}
          disabled={false}
          time={4 + (1096 - 1000) / 64}
          replace={replace}
          seek={vi.fn()}
        >
          <ClipCaptureAndTextSection
            clip={clip}
            readOnly={false}
            readOnlyReason={undefined}
            cameraPreview={null}
            commit={() => true}
            commitNumber={() => () => true}
          />
        </CameraEditorProvider>
      </DesktopClientProvider>,
    );

    const linearRadio = await screen.findByRole('radio', { name: '线性' });
    const cubicRadio = screen.getByRole('radio', { name: '平滑曲线' });
    expect(linearRadio.getAttribute('aria-checked')).toBe('true');
    expect(cubicRadio.getAttribute('aria-checked')).toBe('false');

    // Linear quarter point between tick 1064 (x=10) and tick 1192 (x=40) is x=17.5.
    const xInput = await screen.findByLabelText<HTMLInputElement>('X');
    expect(Number(xInput.value)).toBeCloseTo(17.5, 2);

    fireEvent.click(cubicRadio);
    expect(replace).toHaveBeenCalledOnce();
    const cubicClip = replace.mock.calls[0]![0] as TimelineClip;
    expect(cubicClip.capture_intent!.camera_keys.every((key) => key.interpolation === 'cubic')).toBe(true);

    rerender(
      <DesktopClientProvider client={mockClient(true)}>
        <CameraEditorProvider
          projectId="proj-1"
          revision={2}
          clip={cubicClip}
          activeId={cubicClip.id}
          disabled={false}
          time={4 + (1096 - 1000) / 64}
          replace={replace}
          seek={vi.fn()}
        >
          <ClipCaptureAndTextSection
            clip={cubicClip}
            readOnly={false}
            readOnlyReason={undefined}
            cameraPreview={null}
            commit={() => true}
            commitNumber={() => () => true}
          />
        </CameraEditorProvider>
      </DesktopClientProvider>,
    );

    // Smoothstep at t=0.25 => 10 + 30 * 0.15625 = 14.6875 -> displayed as 14.688.
    await waitFor(() => expect(Number(screen.getByLabelText<HTMLInputElement>('X').value)).toBeCloseTo(14.688, 3));
    expect(screen.getByRole('radio', { name: '平滑曲线' }).getAttribute('aria-checked')).toBe('true');

    // Adding a keyframe while cubic is active preserves cubic interpolation on all keys.
    fireEvent.click(screen.getByRole('button', { name: '添加机位关键帧' }));
    expect(replace).toHaveBeenCalledTimes(2);
    const addedClip = replace.mock.calls[1]![0] as TimelineClip;
    expect(addedClip.capture_intent!.camera_keys).toHaveLength(3);
    expect(addedClip.capture_intent!.camera_keys.every((key) => key.interpolation === 'cubic')).toBe(true);

    // Toggling back to linear strips interpolation.
    fireEvent.click(screen.getByRole('radio', { name: '线性' }));
    expect(replace).toHaveBeenCalledTimes(3);
    const linearAgain = replace.mock.calls[2]![0] as TimelineClip;
    expect(linearAgain.capture_intent!.camera_keys.every((key) => !('interpolation' in key))).toBe(true);
  });
});
