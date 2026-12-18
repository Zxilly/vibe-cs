import { describe, expect, it } from 'vitest';

import type { TimelineClip } from '../../../shared/desktop/dto';
import {
  groupMediaItemsByKind,
  hoverScrubTime,
  mediaKindCounts,
  organizeMediaItems,
} from './mediaLibraryOrganize';
import type { ProjectMediaItem } from './types';

function item(key: string, overrides: Partial<ProjectMediaItem> = {}): ProjectMediaItem {
  return {
    key,
    name: key,
    durationSeconds: 1,
    kind: 'video',
    state: 'imported',
    previewAssetId: null,
    isStillImage: false,
    timelineClip: null,
    sourceAsset: null,
    ...overrides,
  };
}

const CLIP = {} as TimelineClip;
const ITEMS = [
  item('clip 10', { durationSeconds: 3 }),
  item('voice', { kind: 'audio', durationSeconds: 9 }),
  item('clip 2', { durationSeconds: null, timelineClip: CLIP, state: 'recorded' }),
  item('poster', { isStillImage: true, durationSeconds: 5 }),
];

describe('media library organization', () => {
  it('counts quick type filters with still images separated from video', () => {
    expect(mediaKindCounts(ITEMS)).toEqual({ all: 4, video: 2, audio: 1, image: 1 });
  });

  it('keeps Project order by default and filters by type without copying items', () => {
    expect(organizeMediaItems(ITEMS, 'all', 'project')).toBe(ITEMS);
    expect(organizeMediaItems(ITEMS, 'video', 'project').map((entry) => entry.key)).toEqual(['clip 10', 'clip 2']);
  });

  it('sorts by natural name, longest duration and timeline usage stably', () => {
    expect(organizeMediaItems(ITEMS, 'video', 'name').map((entry) => entry.key)).toEqual(['clip 2', 'clip 10']);
    expect(organizeMediaItems(ITEMS, 'all', 'duration').map((entry) => entry.key)).toEqual(['voice', 'poster', 'clip 10', 'clip 2']);
    expect(organizeMediaItems(ITEMS, 'all', 'usage').map((entry) => entry.key)).toEqual(['clip 2', 'clip 10', 'voice', 'poster']);
  });

  it('groups by type in video, audio, image order and omits empty groups', () => {
    expect(groupMediaItemsByKind(ITEMS.slice(0, 2)).map((group) => group.kind)).toEqual(['video', 'audio']);
  });

  it('quantizes hover scrub into bounded source-range steps', () => {
    expect(hoverScrubTime({ start: 2, end: 10 }, 0)).toBe(2);
    expect(hoverScrubTime({ start: 2, end: 10 }, 0.5)).toBe(6);
    expect(hoverScrubTime({ start: 2, end: 10 }, 1.4)).toBe(9);
    expect(hoverScrubTime({ start: 2, end: 10 }, -1)).toBe(2);
  });
});
