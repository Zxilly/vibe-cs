import { applyMockPatch, mockChangeGroups, mockProject, revertMockChangeGroup } from '../mockProjectEdits';
import { mockHudIcons } from '../mockHudIcons';
import { PREVIEW_DELIVERY_GATE } from '../projectFixtures';
import cameraFixture from '../fixtures/camera-preview';
import type {
  AgentWorkspaceSettings,
  AppConfig,
  AvatarCacheStatus,
  CleanupMissingOutputsResult,
  CleanupStagedOutputsResult,
  DeleteOutputResult,
  DemoPlaybackStatus,
  DemoWatchStatus,
  DetectedPaths,
  ExportJobRecord,
  LineupDirectoryPage,
  MatchDownloadJob,
  PlayerDirectoryPage,
  PlayerProfile,
  ProjectPatch,
  QuickCheckResponse,
  RecoveryScan,
  RecoveryStatus,
  ReplayCacheStatus,
  RuntimeState,
  StorageStatus,
} from '../../shared/desktop/dto';
import {
  ANALYSIS_RUN,
  ANALYSIS_RUN_DETAILS,
  DATA_DIR,
  DEMOS,
  MATCH_HISTORY,
  NAVI_DEMO,
  NOW,
  RECORDING_JOB,
  REVIEW_TAGS,
  analysisOf,
  demoMetadataOf,
  paged,
  radarMetadataOf,
  roundMetadataOf,
} from './libraryFixtures';
import {
  ACTIVITIES,
  EXPORT_JOB_DETAIL,
  MEDIA_ASSETS,
  OUTPUTS,
  RECORDED_CLIPS,
  RECORDING_JOB_DETAIL,
  STAGED,
  TERMINAL_ACTIVITY_STATUSES,
  activitySearchText,
  computeActivitySummary,
} from './activityOutputFixtures';
import {
  AGENT_SESSIONS,
  AGENT_SETTINGS,
  AGENT_STORAGE,
  CONFIG,
  COVERAGE,
  HLAE,
  PLAYERS,
  matchReviewOf,
  playerHeatmap,
  playerMaps,
  playerMatches,
} from './playerSystemFixtures';

export type Handler = (context: {
  params: Record<string, string>;
  query: URLSearchParams;
  body: unknown;
}) => unknown;

/** Bytes per map that has been asked for, as the settings cache summary reports. */
const GEOMETRY_CACHE = new Map<string, number>();

/** Project ids deleted during a browser dev session. */
const DELETED_PROJECT_IDS = new Set<string>();

/** Activity ids dismissed during a browser dev session. */
const DISMISSED_ACTIVITY_IDS = new Set<string>();

function fixtureScenario(): string | null {
  return globalThis.localStorage?.getItem('vibe-cs.dev.fixture') ?? null;
}

function emptyLibraryScenario(): boolean {
  return fixtureScenario() === 'empty-library';
}

function noProjectsScenario(): boolean {
  return fixtureScenario() === 'empty-library' || fixtureScenario() === 'no-projects';
}

export const ROUTES: Array<[string, string, Handler]> = [
  ['GET', '/source-assets/hud-icons', () => mockHudIcons()],
  ['GET', '/source-assets/map-geometry', () => ({ files: GEOMETRY_CACHE.size, bytes: [...GEOMETRY_CACHE.values()].reduce((sum, bytes) => sum + bytes, 0) })],
  ['DELETE', '/source-assets/map-geometry', () => { GEOMETRY_CACHE.clear(); return undefined; }],

  /* setup and runtime */
  ['GET', '/app/runtime-state', () => ({
    version: '0.1.0-dev',
    data_dir: DATA_DIR,
    active_recording_job: RECORDING_JOB,
    runtime_session: 'recording',
  } satisfies RuntimeState)],
  ['GET', '/config/quick-check', () => ({
    checked_at: NOW,
    checks: [
      { kind: 'game', state: 'ready', label: 'Counter-Strike 2', detail: 'D:\\Steam\\steamapps\\common\\Counter-Strike Global Offensive\\game\\bin\\win64\\cs2.exe' },
      { kind: 'hlae', state: 'ready', label: 'HLAE', detail: '托管版本 2.152.0，已校验签名。' },
      { kind: 'encoder', state: 'missing', label: 'NVENC 编码器', detail: '未检测到可用的硬件编码器，将回退到软件编码。', action_path: '/settings' },
    ],
  } satisfies QuickCheckResponse)],
  ['GET', '/config', () => CONFIG],
  ['PUT', '/config', ({ body }) => ({ ...CONFIG, ...(body as Partial<AppConfig>) })],
  ['POST', '/config/detect-paths', () => ({
    cs2_path: CONFIG.cs2_path,
    steam_path: CONFIG.steam_path,
  } satisfies DetectedPaths)],
  ['GET', '/storage/status', () => ({
    data_dir: DATA_DIR,
    directory_bytes: 18_339_020_800,
    filesystem_total_bytes: 1_000_204_886_016,
    filesystem_available_bytes: 412_316_860_416,
    file_count: 1_284,
    directory_count: 47,
    scan_complete: true,
    checked_at: NOW,
  } satisfies StorageStatus)],
  ['GET', '/config-backup/status', () => ({
    recovery_required: false,
    affected_files: [],
  } satisfies RecoveryStatus)],
  ['POST', '/config-backup/restore', () => ({ recovery_required: false, affected_files: [] } satisfies RecoveryStatus)],
  ['POST', '/app/diagnostics/export', () => ({ path: `${DATA_DIR}\\diagnostics\\2026-08-15.zip` })],

  /* the demo library */
  ['GET', '/demos/compact', ({ query }) => {
    if (emptyLibraryScenario()) return paged([]);
    const search = (query.get('search') ?? '').trim().toLocaleLowerCase();
    const map = query.get('map_name');
    const status = query.get('status');
    const items = DEMOS.filter((demo) => {
      if (search && !demo.display_name.toLocaleLowerCase().includes(search)
        && !demo.file_name.toLocaleLowerCase().includes(search)) return false;
      if (map && demo.map_name !== map) return false;
      if (status && demo.status !== status) return false;
      return true;
    });
    return paged(items);
  }],
  ['GET', '/demos/maps', () =>
    [...new Set(DEMOS.map((demo) => demo.map_name).filter((name): name is string => name !== null))].toSorted()],
  ['GET', '/demos/watch/status', () => ({
    running: true,
    roots: [{ path: 'D:\\CS2\\demos', state: 'watching', message: null }],
    last_scan_at: '2026-08-15T08:56:00Z',
    last_event_at: '2026-08-13T15:58:00Z',
    last_error: null,
    imported: 3,
    updated: 1,
    missing: 0,
  } satisfies DemoWatchStatus)],
  ['POST', '/demos/watch/rescan', () => ({
    running: true,
    roots: [{ path: 'D:\\CS2\\demos', state: 'watching', message: null }],
    last_scan_at: NOW,
    last_event_at: '2026-08-13T15:58:00Z',
    last_error: null,
    imported: 3,
    updated: 1,
    missing: 0,
  } satisfies DemoWatchStatus)],
  ['GET', '/demos/:id', ({ params }) => DEMOS.find((demo) => demo.id === params.id) ?? DEMOS[0]],
  ['GET', '/demos/:id/metadata', ({ params }) => demoMetadataOf(params.id ?? NAVI_DEMO)],
  ['GET', '/demos/:id/rounds/:round/metadata', ({ params }) =>
    roundMetadataOf(params.id ?? NAVI_DEMO, Math.max(1, Number(params.round ?? 1)))],
  ['GET', '/demos/:id/analysis', ({ params }) => analysisOf(params.id ?? '')],
  ['GET', '/demos/:id/analysis-runs/active', ({ params }) =>
    params.id === '5b81e4c7-22d4-4a6e-9d21-6b0f1a2c3d42' ? ANALYSIS_RUN_DETAILS[ANALYSIS_RUN] : null],
  ['POST', '/demos/:id/review', ({ params, body }) => matchReviewOf(params.id ?? NAVI_DEMO, body)],
  ['GET', '/demos/:id/heatmap', () => []],
  ['GET', '/maps/:map/radar/metadata', ({ params }) => radarMetadataOf(params.map ?? 'de_mirage')],
  ['GET', '/analysis-runs/:id/result', ({ params }) => {
    const detail = params.id ? ANALYSIS_RUN_DETAILS[params.id] : undefined;
    return analysisOf(detail?.run.demo_id ?? NAVI_DEMO);
  }],
  ['GET', '/analysis-runs/:id', ({ params }) => {
    const detail = params.id ? ANALYSIS_RUN_DETAILS[params.id] : undefined;
    if (!detail) {
      throw { status: 404, code: 'not_found', message: 'analysis run was not found' };
    }
    return detail;
  }],
  ['GET', '/review-tags', () => REVIEW_TAGS],

  /* activity, outputs */
  ['POST', '/activities/clear', ({ body }) => {
    const state = (body as { state?: string } | null | undefined)?.state;
    let cleared = 0;
    for (const item of ACTIVITIES.items) {
      if (DISMISSED_ACTIVITY_IDS.has(item.id)) continue;
      if (!TERMINAL_ACTIVITY_STATUSES.has(item.status)) continue;
      if (state !== undefined && item.status !== state) continue;
      DISMISSED_ACTIVITY_IDS.add(item.id);
      cleared += 1;
    }
    return { cleared };
  }],
  ['GET', '/activities', ({ query }) => {
    const projectId = query.get('project_id');
    const state = query.get('state');
    const kind = query.get('kind');
    const search = query.get('search')?.toLowerCase() ?? null;
    const visible = ACTIVITIES.items.filter((item) => !DISMISSED_ACTIVITY_IDS.has(item.id));
    const summaryScope = projectId === null
      ? visible
      : visible.filter((item) => item.project_id === projectId);
    const scoped = summaryScope.filter((item) =>
      (kind === null || item.kind === kind)
      && (search === null || activitySearchText(item).includes(search)));
    const filtered = scoped.filter((item) => state === null || (state === 'active'
      ? !TERMINAL_ACTIVITY_STATUSES.has(item.status) : item.status === state));
    const page = Math.max(1, Number(query.get('page') ?? 1));
    const pageSize = Math.max(1, Number(query.get('page_size') ?? 20));
    return {
      items: filtered.slice((page - 1) * pageSize, page * pageSize),
      total: filtered.length,
      page,
      page_size: pageSize,
      summary: computeActivitySummary(summaryScope),
    };
  }],
  ['GET', '/activities/:kind/:id', ({ params }) => {
    const exact = ACTIVITIES.items.find((item) => item.id === `${params.kind}:${params.id}`);
    if (!exact) {
      throw { status: 404, code: 'not_found', message: 'activity was not found' };
    }
    return exact;
  }],
  ['DELETE', '/activities/:kind/:id', ({ params }) => {
    const key = `${params.kind}:${params.id}`;
    const exact = ACTIVITIES.items.find((item) => item.id === key);
    if (!exact) {
      throw { status: 404, code: 'not_found', message: 'activity was not found' };
    }
    if (!TERMINAL_ACTIVITY_STATUSES.has(exact.status)) {
      throw { status: 409, code: 'conflict', message: 'active activities cannot be dismissed' };
    }
    DISMISSED_ACTIVITY_IDS.add(key);
    return undefined;
  }],
  ['DELETE', '/outputs/:kind/:id', ({ params, query }) => {
    const index = OUTPUTS.items.findIndex((item) => item.output_kind === params.kind && item.id === params.id);
    const [removed] = index === -1 ? [] : OUTPUTS.items.splice(index, 1);
    const deleteFile = query.get('delete_file') === 'true';
    const fileDeleted = deleteFile && removed?.managed === true && removed.availability === 'present';
    return {
      id: params.id ?? '',
      output_kind: (params.kind === 'recording' ? 'recording' : 'export'),
      record_deleted: removed !== undefined,
      file_deleted: fileDeleted,
      file_action: fileDeleted ? 'managed_file_deleted' : deleteFile ? 'external_file_preserved' : 'record_only',
      warning: null,
    } satisfies DeleteOutputResult;
  }],
  ['GET', '/outputs/recovery-scan', () => ({
    staged: { files: STAGED.files, bytes: STAGED.bytes, scan_limited: false },
    missing: {
      records: OUTPUTS.items.filter((item) => item.availability === 'missing').length,
      scan_limited: false,
    },
  } satisfies RecoveryScan)],
  ['POST', '/outputs/cleanup-staged', () => {
    const deleted = STAGED.files;
    STAGED.files = 0;
    STAGED.bytes = 0;
    return { inspected: deleted, deleted, failed: 0, scan_limited: false } satisfies CleanupStagedOutputsResult;
  }],
  ['POST', '/outputs/cleanup-missing', () => {
    const inspected = OUTPUTS.items.length;
    const kept = OUTPUTS.items.filter((item) => item.availability !== 'missing');
    const deleted = inspected - kept.length;
    OUTPUTS.items.splice(0, OUTPUTS.items.length, ...kept);
    return { inspected, deleted, scan_limited: false } satisfies CleanupMissingOutputsResult;
  }],
  ['GET', '/outputs', ({ query }) => {
    const items = OUTPUTS.items.filter((item) =>
      (!query.has('project_id') || item.project_id === query.get('project_id'))
      && (!query.has('kind') || item.output_kind === query.get('kind'))
      && (!query.has('status') || item.status === query.get('status')));
    const page = Math.max(1, Number(query.get('page') ?? 1));
    const pageSize = Math.max(1, Number(query.get('page_size') ?? 20));
    return { ...OUTPUTS, items: items.slice((page - 1) * pageSize, page * pageSize), total: items.length, page, page_size: pageSize };
  }],

  /* players, lineups, history */
  ['GET', '/players', () => PLAYERS],
  ['GET', '/players/compare', ({ query }) => {
    const [first, second] = PLAYERS.items as [PlayerDirectoryPage['items'][number], PlayerDirectoryPage['items'][number]];
    const left = PLAYERS.items.find((item) => item.steam_id === query.get('left')) ?? first;
    const right = PLAYERS.items.find((item) => item.steam_id === query.get('right')) ?? second;
    return { players: [left, right], coverage: COVERAGE };
  }],
  ['GET', '/players/:steamId', ({ params }) => ({
    player: PLAYERS.items.find((item) => item.steam_id === params.steamId)
      ?? (PLAYERS.items[0] as PlayerDirectoryPage['items'][number]),
    coverage: COVERAGE,
  } satisfies PlayerProfile)],
  ['GET', '/players/:steamId/matches', ({ params }) => playerMatches(params.steamId ?? '')],
  ['GET', '/players/:steamId/maps', ({ params }) => playerMaps(params.steamId ?? '')],
  ['GET', '/players/:steamId/heatmap', ({ params, query }) =>
    playerHeatmap(params.steamId ?? '', query.get('map') ?? 'de_mirage')],
  ['GET', '/lineups', () => ({
    items: [], total: 0, page: 1, page_size: 20,
    coverage: { evaluated_demos: 3, verified_demos: 3, total_analyses: 3, projection_complete: true },
  } satisfies LineupDirectoryPage)],
  ['GET', '/match-history/matches', () => paged(MATCH_HISTORY)],
  ['GET', '/match-history/downloads/active', () => [] as MatchDownloadJob[]],

  /* the Agent workspace */
  ['GET', '/agent/sessions', () => AGENT_SESSIONS],
  ['GET', '/agent/workspace/settings', () => AGENT_SETTINGS],
  ['PUT', '/agent/workspace/settings', ({ body }) => ({ ...AGENT_SETTINGS, ...(body as Partial<AgentWorkspaceSettings>) })],
  ['GET', '/agent/workspace/storage', () => AGENT_STORAGE],

  /* recording */
  ['GET', '/playback/status', () => ({
    executable_available: true,
    executable: HLAE.cs2_executable,
    gsi_installed: true,
    gsi_fresh: false,
    gsi_sequence: 0,
    gsi_received_at: null,
    map_name: null,
    map_phase: null,
    player_name: null,
    player_activity: null,
    ready_to_launch: true,
    gsi_ready: false,
    warnings: [],
  } satisfies DemoPlaybackStatus)],
  ['GET', '/hlae/status', () => HLAE],
  ['GET', '/recording/jobs/:id', () => RECORDING_JOB_DETAIL],
  ['POST', '/recording/jobs/:id/cancel', () => ({ ...RECORDING_JOB_DETAIL, status: 'cancelling' as const })],

  /* editing and delivery */
  ['GET', '/projects', () => (
    noProjectsScenario()
      ? []
      : [mockProject()].filter((project) => !DELETED_PROJECT_IDS.has(project.id))
  )],
  ['GET', '/projects/:id', ({ params }) => {
    const project = mockProject();
    if (params['id'] && DELETED_PROJECT_IDS.has(params['id'])) {
      throw { status: 404, code: 'not_found', message: 'project was not found' };
    }
    return project;
  }],
  ['DELETE', '/projects/:id', ({ params }) => {
    const id = params['id'];
    if (id && DELETED_PROJECT_IDS.has(id)) {
      throw { status: 404, code: 'not_found', message: 'project was not found' };
    }
    if (id) DELETED_PROJECT_IDS.add(id);
    return undefined;
  }],
  ['POST', '/projects/:id/clips/:clip/camera-preview', ({ params, body }) => {
    const clip = mockProject().document.tracks.flatMap((track) => track.clips).find((clip) => clip.id === params['clip']);
    const pov = clip?.capture_intent?.camera_style === 'pov';
    return { projectId: params['id'], clipId: params['clip'], revision: (body as { revision: number }).revision,
      preview: { ...cameraFixture.preview, plan: pov ? null : cameraFixture.preview.plan },
      inspection: pov ? null : cameraFixture.inspection,
    };
  }],
  ['PATCH', '/projects/:id', ({ body }) => applyMockPatch(body as ProjectPatch)],
  ['POST', '/projects/:id/change-groups/:group/revert', ({ params, body }) =>
    revertMockChangeGroup(params['group'] ?? '', (body as { expected_revision: number }).expected_revision)],
  ['GET', '/projects/:id/delivery-gate', () => ({ ...PREVIEW_DELIVERY_GATE, revision: mockProject().revision })],
  ['GET', '/projects/:id/change-groups', mockChangeGroups],
  ['GET', '/projects/:id/edit-lease', () => null],
  ['GET', '/projects/:id/render-previews', () => []],
  ['GET', '/projects/:id/export-chains', () => []],
  ['DELETE', '/projects/:id/export-chains/:recordingJobId', ({ params }) => ({
    recording_job_id: params['recordingJobId'] ?? '',
    project_id: params['id'] ?? '',
    base_revision: mockProject().revision,
    encoder: 'auto',
    quality: 80,
    range_start_seconds: null,
    range_end_seconds: null,
    status: 'cancelled',
    export_job_id: null,
    error: 'Chained export was cancelled by user',
    created_at: NOW,
    updated_at: NOW,
  })],
  ['GET', '/projects/:id/nested-sequences', () => []],
  ['GET', '/editor/presets', () => ({ items: [] })],
  ['GET', '/media/assets', () => ({ items: MEDIA_ASSETS })],
  ['GET', '/recorded-clips', () => paged(RECORDED_CLIPS)],
  ['GET', '/exports', () => ({ items: [] as ExportJobRecord[] })],
  ['GET', '/exports/:id', () => EXPORT_JOB_DETAIL],

  /* caches */
  ['GET', '/avatar-cache', () => ({
    entries: 128, bytes: 4_194_304, maximum_entries: 2_000, maximum_bytes: 134_217_728,
    scan_complete: true, checked_at: NOW,
  } satisfies AvatarCacheStatus)],
  ['GET', '/replay-cache', () => ({
    entries: 12, bytes: 671_088_640, maximum_entries: 64, maximum_bytes: 8_589_934_592,
    scan_complete: true, checked_at: NOW,
  } satisfies ReplayCacheStatus)],
];
