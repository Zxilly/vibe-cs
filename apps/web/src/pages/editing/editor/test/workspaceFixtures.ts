import type { Project, ProjectDeliveryGate, TimelineClip, TimelineTrack } from '../../../../shared/desktop/dto';

export const STORY_ID = '00000000-0000-4000-8000-000000000010';
export const CLIP_A = '00000000-0000-4000-8000-000000000011';
export const CLIP_B = '00000000-0000-4000-8000-000000000012';
export const CLIP_C = '00000000-0000-4000-8000-000000000019';
export const LINKED_AUDIO_CLIP_ID = '00000000-0000-4000-8000-000000000090';
export const LINK_GROUP_ID = '00000000-0000-4000-8000-000000000091';

export function clip(id: string, name: string): TimelineClip {
  return {
    id,
    name,
    capture_intent: null,
    material: { kind: 'planned' },
    placement: { start: 0, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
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

export function deliveryGateFor(project: Project): ProjectDeliveryGate {
  const blockers: ProjectDeliveryGate['blockers'] = [];
  for (const candidate of project.document.tracks.flatMap((track) => track.clips)) {
    if (!candidate.placement.enabled || candidate.text !== null) continue;
    if (candidate.material.kind === 'planned') {
      blockers.push({ clip_id: candidate.id, state: candidate.capture_intent === null ? 'unbound' : 'unrecorded' });
      continue;
    }
    if (candidate.placement.source_out > candidate.material.media_duration_seconds + 0.001) {
      blockers.push({ clip_id: candidate.id, state: 'stale' });
    }
  }
  // Mirrors `get_delivery_gate`: an empty sequence has nothing to block and nothing to deliver.
  const hasEnabledContent = project.document.tracks.some((track) => track.clips.some((candidate) => candidate.placement.enabled));
  return { project_id: project.id, revision: project.revision, ready: hasEnabledContent && blockers.length === 0, blockers };
}

export const PROJECT: Project = {
  id: '00000000-0000-4000-8000-000000000001',
  name: '统一作品',
  revision: 1,
  document: {
    width: 1920,
    height: 1080,
    fps: 60,
    duration_seconds: 60,
    story_track_id: STORY_ID,
    tracks: [
      {
        id: STORY_ID,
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
        clips: [
          clip(CLIP_A, 'A'),
          {
            ...clip(CLIP_B, 'B'),
            material: { kind: 'asset', asset_id: 'asset-b', media_duration_seconds: 5 },
            placement: { start: 5, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
          },
        ],
      },
      { id: '00000000-0000-4000-8000-000000000013', name: 'Music', kind: 'audio', order: 1, muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false, clips: [] },
    ],
    markers: [],
    settings: { source_demo_ids: [], ripple_sequence_markers: false, use_media_proxies: false },
  },
  created_at: '2026-08-28T00:00:00Z',
  updated_at: '2026-08-28T00:00:00Z',
};

export const RECORDED_PROJECT: Project = {
  ...PROJECT,
  document: {
    ...PROJECT.document,
    duration_seconds: 10,
    tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
      ...track,
      clips: [
        { ...clip(CLIP_A, 'A'), material: { kind: 'asset', asset_id: 'asset-a', media_duration_seconds: 5 } },
        {
          ...clip(CLIP_B, 'B'),
          material: { kind: 'asset', asset_id: 'asset-b', media_duration_seconds: 6 },
          placement: { start: 5, duration: 5, source_in: 1, source_out: 6, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
        },
      ],
    }),
  },
};

export const RECORDABLE_PROJECT: Project = {
  ...PROJECT,
  document: {
    ...PROJECT.document,
    tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
      ...track,
      clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
        ...candidate,
        capture_intent: {
          demo_id: '00000000-0000-4000-8000-000000000200',
          highlight_id: null,
          player_id: 'player-a',
          start_tick: 100,
          end_tick: 200,
          pre_roll_seconds: 1,
          post_roll_seconds: 1,
          victim_pov: false,
          camera_keys: [], camera_style: 'pov',
          presentation: null,
        },
      }),
    }),
  },
};

export function linkedProject(): Project {
  const audioClip: TimelineClip = {
    ...clip(LINKED_AUDIO_CLIP_ID, 'Bed'),
    material: { kind: 'asset', asset_id: 'asset-audio', media_duration_seconds: 30 },
    placement: { start: 12, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    link_group_id: LINK_GROUP_ID,
  };
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
        ? { ...track, clips: track.clips.map((candidate) => candidate.id === CLIP_A ? { ...candidate, link_group_id: LINK_GROUP_ID } : candidate) }
        : track.kind === 'audio' ? { ...track, clips: [audioClip] } : track),
    },
  };
}

export function groupedProject(): Project {
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
        ? { ...track, clips: track.clips.map((candidate) => ({ ...candidate, group_id: '00000000-0000-4000-8000-000000000170' })) }
        : track),
    },
  };
}

export function outOfSyncProject(): Project {
  const video: TimelineTrack = {
    id: '00000000-0000-4000-8000-000000000171', name: 'Detached video', kind: 'video', order: 2,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
    clips: [{
      ...clip('00000000-0000-4000-8000-000000000172', 'Detached video'),
      placement: { start: 2 + 2 / 60, duration: 2, source_in: 0, source_out: 2, speed: 1, reverse: false, frame_hold_source_time: null, volume: 0, pan: 0, enabled: true },
      metadata: { sync_reference_group_id: 'detached', sync_reference_start: 2 },
      link_group_id: null,
    }],
  };
  const audioClip: TimelineClip = {
    ...clip('00000000-0000-4000-8000-000000000173', 'Detached audio'),
    placement: { start: 2, duration: 2, source_in: 0, source_out: 2, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    metadata: { sync_reference_group_id: 'detached', sync_reference_start: 2 },
    link_group_id: null,
  };
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      tracks: [...PROJECT.document.tracks.map((track) => track.kind === 'audio' ? { ...track, clips: [audioClip] } : track), video],
    },
  };
}

export function targetedRangeProject(): Project {
  const audioClip: TimelineClip = {
    ...clip('00000000-0000-4000-8000-000000000092', 'Range audio'),
    material: { kind: 'asset', asset_id: 'asset-range-audio', media_duration_seconds: 10 },
    placement: { start: 0, duration: 10, source_in: 0, source_out: 10, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
  };
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      tracks: PROJECT.document.tracks.map((track) => track.kind === 'audio'
        ? { ...track, clips: [audioClip] }
        : track),
    },
  };
}

export function razorLinkedProject(): Project {
  const linkGroupId = '00000000-0000-4000-8000-000000000093';
  const audioClip: TimelineClip = {
    ...clip('00000000-0000-4000-8000-000000000094', 'A audio'),
    material: { kind: 'asset', asset_id: 'asset-a', media_duration_seconds: 5 },
    placement: { start: 0, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    link_group_id: linkGroupId,
  };
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
        ? {
            ...track,
            clips: track.clips.map((candidate) => candidate.id === CLIP_A
              ? { ...candidate, link_group_id: linkGroupId }
              : candidate),
          }
        : track.kind === 'audio' ? { ...track, clips: [audioClip] } : track),
    },
  };
}

export function navigationProject(): Project {
  const overlay: TimelineTrack = {
    id: '00000000-0000-4000-8000-000000000095',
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
    clips: [{
      ...clip('00000000-0000-4000-8000-000000000096', 'Overlay'),
      placement: { start: 2, duration: 6, source_in: 0, source_out: 6, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    }],
  };
  return {
    ...PROJECT,
    document: { ...PROJECT.document, tracks: [...PROJECT.document.tracks, overlay] },
  };
}

export function syncLockProject(): Project {
  const overlay: TimelineTrack = {
    id: '00000000-0000-4000-8000-000000000097',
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
    clips: [{
      ...clip('00000000-0000-4000-8000-000000000098', 'Overlay'),
      placement: { start: 6, duration: 2, source_in: 0, source_out: 2, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    }],
  };
  return {
    ...PROJECT,
    document: { ...PROJECT.document, tracks: [...PROJECT.document.tracks, overlay] },
  };
}

export function crossTrackProject(): Project {
  const source: TimelineTrack = {
    id: '00000000-0000-4000-8000-000000000160', name: 'Source V2', kind: 'video', order: 2,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
    clips: [{
      ...clip('00000000-0000-4000-8000-000000000161', 'Move me'),
      placement: { start: 2, duration: 2, source_in: 0, source_out: 2, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    }],
  };
  const target: TimelineTrack = {
    id: '00000000-0000-4000-8000-000000000162', name: 'Target V3', kind: 'video', order: 3,
    muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
    clips: [{
      ...clip('00000000-0000-4000-8000-000000000163', 'Covered'),
      placement: { start: 0, duration: 10, source_in: 0, source_out: 10, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    }],
  };
  return {
    ...PROJECT,
    document: { ...PROJECT.document, tracks: [...PROJECT.document.tracks, source, target] },
  };
}

export function slideProject(): Project {
  const recorded = (id: string, name: string, start: number, duration: number, sourceIn: number): TimelineClip => ({
    ...clip(id, name),
    material: { kind: 'asset', asset_id: `asset-${name.toLowerCase()}`, media_duration_seconds: 10 },
    placement: {
      ...clip(id, name).placement,
      start,
      duration,
      source_in: sourceIn,
      source_out: sourceIn + duration,
    },
  });
  return {
    ...PROJECT,
    document: {
      ...PROJECT.document,
      duration_seconds: 10,
      tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
        ? {
            ...track,
            clips: [
              recorded(CLIP_A, 'A', 0, 4, 0),
              recorded(CLIP_B, 'B', 4, 2, 1),
              recorded(CLIP_C, 'C', 6, 4, 2),
            ],
          }
        : track),
    },
  };
}
