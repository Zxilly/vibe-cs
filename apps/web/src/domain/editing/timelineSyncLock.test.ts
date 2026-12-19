import { describe, expect, it } from 'vitest';

import type { EditorMarker, TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import {
  expandSyncLockedStoryRippleUpdates,
  planRippleSequenceMarkers,
  storyRippleTimeAnchors,
} from './timelineSyncLock';

const marker = (id: string, time: number, duration = 0): EditorMarker => ({
  id,
  time,
  duration,
  label: id,
  color: '#2F6FED',
  kind: 'comment',
  comment: '',
});

function clip(id: string, start: number, duration: number): TimelineClip {
  return {
    id,
    name: id,
    capture_intent: null,
    material: { kind: 'planned' },
    placement: { start, duration, source_in: 0, source_out: duration, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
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
}

function track(id: string, clips: readonly TimelineClip[], locked = false): TimelineTrack {
  return {
    id,
    name: id,
    kind: 'video',
    order: 0,
    muted: false,
    solo: false,
    volume: 1,
    pan: 0,
    keyframes: [],
    locked,
    hidden: false,
    clips: [...clips],
  };
}

describe('Timeline Sync Lock', () => {
  it('derives cumulative offsets from stable Story clip identities', () => {
    const before = [clip('a', 0, 5), clip('b', 5, 5), clip('c', 10, 5), clip('d', 15, 5)];
    const after = [clip('b', 0, 5), clip('d', 5, 5)];

    expect(storyRippleTimeAnchors(before, after, 60)).toEqual([
      { time: 5, offset: -5 },
      { time: 15, offset: -10 },
    ]);
  });

  it('shifts only eligible clips that begin after each Story ripple boundary', () => {
    const story = track('story', [clip('a', 0, 5), clip('b', 5, 5), clip('c', 10, 5)]);
    const synced = track('synced', [clip('crossing', 4, 3), clip('late', 11, 1)]);
    const disabled = track('disabled', [clip('still', 11, 1)]);
    const locked = track('locked', [clip('locked-clip', 11, 1)], true);
    const nextStoryClips = [clip('b', 0, 5), clip('c', 5, 5)];

    expect(expandSyncLockedStoryRippleUpdates({
      tracks: [story, synced, disabled, locked],
      storyTrackId: story.id,
      updates: [{ trackId: story.id, clips: nextStoryClips }],
      syncLockedTrackIds: new Set([synced.id, locked.id]),
      fps: 60,
    })).toEqual([
      { trackId: story.id, clips: nextStoryClips },
      {
        trackId: synced.id,
        clips: [clip('crossing', 4, 3), clip('late', 6, 1)],
      },
    ]);
  });

  it('ends a local offset instead of moving free clips after unchanged Story content', () => {
    const story = track('story', [clip('a', 0, 5), clip('b', 5, 5), clip('c', 10, 5)]);
    const synced = track('synced', [clip('middle', 8, 1), clip('later', 12, 1)]);
    const nextStoryClips = [clip('a', 0, 6), clip('b', 6, 4), clip('c', 10, 5)];
    expect(expandSyncLockedStoryRippleUpdates({
      tracks: [story, synced],
      storyTrackId: story.id,
      updates: [{ trackId: story.id, clips: nextStoryClips }],
      syncLockedTrackIds: new Set([synced.id]),
      fps: 60,
    })).toEqual([
      { trackId: story.id, clips: nextStoryClips },
      { trackId: synced.id, clips: [clip('middle', 9, 1), clip('later', 12, 1)] },
    ]);
  });

  it('does not reinterpret a Story reorder as a Timeline ripple', () => {
    const before = [clip('a', 0, 5), clip('b', 5, 5)];
    const after = [clip('b', 0, 5), clip('a', 5, 5)];
    expect(storyRippleTimeAnchors(before, after, 60)).toEqual([]);
  });
});

describe('sequence marker ripple planning', () => {
  it('moves downstream markers and resizes a marker spanning the edit point', () => {
    const plan = planRippleSequenceMarkers(
      [marker('before', 2), marker('span', 4, 3), marker('after', 8)],
      [clip('a', 0, 5), clip('b', 5, 5)],
      [clip('a', 0, 3), clip('b', 3, 5)],
      true,
      60,
    );
    expect(plan?.markers.map((item) => [item.id, item.time, item.duration])).toEqual([
      ['before', 2, 0],
      ['span', 4, 1],
      ['after', 6, 0],
    ]);
  });

  it('applies every offset when one Human Edit removes nonadjacent Story clips', () => {
    const plan = planRippleSequenceMarkers(
      [marker('middle', 8), marker('tail', 18), marker('span', 8, 10)],
      [clip('a', 0, 5), clip('b', 5, 5), clip('c', 10, 5), clip('d', 15, 5)],
      [clip('b', 0, 5), clip('d', 5, 5)],
      true,
      60,
    );
    expect(plan?.markers.map((item) => [item.id, item.time, item.duration])).toEqual([
      ['middle', 3, 0], ['tail', 8, 0], ['span', 3, 5],
    ]);
  });

  it('stops a local Story offset when later content returns to its original time', () => {
    const plan = planRippleSequenceMarkers(
      [marker('middle', 8), marker('tail', 12)],
      [clip('a', 0, 5), clip('b', 5, 5), clip('c', 10, 5)],
      [clip('a', 0, 6), clip('b', 6, 4), clip('c', 10, 5)],
      true,
      60,
    );
    expect(plan?.markers.map((item) => item.time)).toEqual([9, 12]);
  });

  it('leaves markers fixed when the setting is disabled', () => {
    expect(planRippleSequenceMarkers(
      [marker('fixed', 8)],
      [clip('a', 0, 5), clip('b', 5, 5)],
      [clip('a', 0, 3), clip('b', 3, 5)],
      false,
      60,
    )).toBeNull();
  });

  it('uses the old Story end when the last clip changes duration', () => {
    const plan = planRippleSequenceMarkers(
      [marker('tail', 10), marker('later', 12)],
      [clip('a', 0, 10)],
      [clip('a', 0, 8)],
      true,
      60,
    );
    expect(plan?.markers.map((item) => item.time)).toEqual([8, 10]);
  });
});
