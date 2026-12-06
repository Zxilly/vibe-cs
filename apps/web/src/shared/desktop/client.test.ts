import { afterEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { DesktopError, commands, desktopMediaUrl, normalizeDemo, normalizeSide, request } from './client';
import type { AppConfig, DemoRecord, MatchAnalysisRecord } from './dto';

function matchAnalysisRecord(): MatchAnalysisRecord {
  const unavailable = { available: false, reason: 'No parsed evidence.' };
  return {
    demo_id: 'demo-1',
    map_name: 'de_mirage',
    tick_rate: 64,
    duration_seconds: 90,
    verified_total_ticks: null,
    teams: [],
    players: [{
      steam_id: '7656119', spectator_slot: 3, name: 'Player', team: 'CT', kills: 1, deaths: 0,
      assists: 0, headshots: 1, damage: 100, adr: 100, kill_death_ratio: 1.5, score: 2,
    }],
    rounds: [],
    highlights: [],
    insights: {
      round_economy: [],
      player_utility: [],
      matchups: [],
      availability: {
        purchase_events: unavailable,
        purchase_spend: unavailable,
        utility_events: unavailable,
        utility_damage: unavailable,
        flash_effects: unavailable,
        matchups: unavailable,
      },
    },
  };
}

function playerDirectoryItem(steamId: string) {
  return {
    steam_id: steamId,
    name: 'Player',
    aliases: [],
    aliases_total: 0,
    last_team: null,
    last_match_date: null,
    last_cataloged_at: '2026-08-13T18:44:19Z',
    stats: {
      matches: 1,
      kills: 1,
      deaths: 1,
      assists: 0,
      headshots: 0,
      damage: 100,
      average_adr: 100,
      average_kill_death_ratio: 1,
    },
    steam: {
      state: 'not_configured',
      persona_name: null,
      real_name: null,
      profile_url: null,
      country_code: null,
      persona_state: null,
      last_logoff: null,
      created_at: null,
      avatar_url: null,
      reason: 'Steam Web API key is not configured',
    },
  };
}

describe('desktop command client', () => {
  afterEach(() => {
    invokeMock.mockReset();
    vi.unstubAllGlobals();
  });

  it('does not expose retired OBS control commands', () => {
    for (const command of [
      'testObs',
      'getObsStatus',
      'startObs',
      'diagnoseObs',
      'getObsVideoTuningPlan',
      'applyObsVideoTuningPlan',
      'listObsVideoBackups',
      'restoreObsVideoBackup',
      'deleteObsVideoBackup',
    ]) {
      expect(commands).not.toHaveProperty(command);
    }
    expect(commands).not.toHaveProperty('checkHlaeStatus');
  });

  it('sends the exact managed-HLAE settings contract', async () => {
    const config: AppConfig = {
      locale: 'zh-CN', theme: 'dark', update_manifest_url: '', data_dir: '', demo_watch_paths: [],
      cs2_path: 'C:/CS2/cs2.exe', steam_path: 'C:/Steam/steam.exe',
      steam: { steam_id: '', web_api_key: '', authentication_code: '', known_share_code: '', maximum_results: 20 },
      steam_has_web_api_key: false, steam_has_authentication_code: false, steam_has_share_code: false,
      llm: {
        provider: '', model: '', base_url: '', api_key: '', prompt: '',
        parameter_style: 'openai', parameters: {},
      },
      llm_has_api_key: false, clear_llm_api_key: false,
      recording: {
        pre_roll_seconds: 3, post_roll_seconds: 2.5,
        resolution: '1920x1080', fps: 60, show_radar: true, show_hud: true,
        voice: 'all_players', camera_fov: 90,
        viewmodel_fov: 68, flash_alpha: 255,
      },
    };
    invokeMock.mockResolvedValue(config);

    await commands.updateConfig(config);

    const body = invokeMock.mock.calls[0]?.[1]?.call.body;
    expect(body).toEqual(config);
  });

  it('sends the exact current audio analysis options when the caller uses product defaults', async () => {
    invokeMock.mockResolvedValue({ beats: [] });

    await commands.analyzeAudioAsset('audio/1');

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/media/assets/audio%2F1/audio-analysis?sample_rate=11025&maximum_duration_seconds=1800&maximum_beats=4096&maximum_onsets=4096&energy_points=512&maximum_sections=24',
      },
    });
  });

  it('uses Tauri invoke instead of an HTTP origin', async () => {
    invokeMock.mockResolvedValue({
      status: 'ok',
      version: '0.1.0',
      started_at: '2026-08-13T00:00:00Z',
    });

    await expect(request('/health', { method: 'POST', body: { probe: true } })).resolves.toEqual({
      status: 'ok',
      version: '0.1.0',
      started_at: '2026-08-13T00:00:00Z',
    });
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/health',
        body: { probe: true },
      },
    });
  });

  it('binds Demo metadata reads and writes to the exact requested Demo', async () => {
    const id = '22222222-2222-4222-8222-222222222222';
    const metadata = {
      demo_id: id,
      match_source: 'faceit',
      comment: 'Review R12',
      tags: [],
      updated_at: '2026-08-14T01:01:00Z',
    };
    invokeMock.mockResolvedValue(metadata);

    await commands.updateDemoMetadata(id, {
      match_source: 'faceit',
      comment: 'Review R12',
      tag_ids: [],
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'put',
        path: `/demos/${id}/metadata`,
        body: { match_source: 'faceit', comment: 'Review R12', tag_ids: [] },
      },
    });

    invokeMock.mockResolvedValue({ ...metadata, demo_id: '33333333-3333-4333-8333-333333333333' });
    await expect(commands.getDemoMetadata(id)).rejects.toThrow(/current contract/i);
  });

  it('updates and deletes one exact shared review tag', async () => {
    const id = '44444444-4444-4444-8444-444444444444';
    const tag = {
      id,
      name: 'Needs review',
      color: '#dc2626',
      created_at: '2026-08-14T01:00:00Z',
      updated_at: '2026-08-14T02:00:00Z',
    };
    invokeMock.mockResolvedValue(tag);

    await expect(commands.updateReviewTag(id, {
      name: 'Needs review',
      color: '#dc2626',
    })).resolves.toEqual(tag);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_call', {
      call: {
        method: 'patch',
        path: `/review-tags/${id}`,
        body: { name: 'Needs review', color: '#dc2626' },
      },
    });

    invokeMock.mockResolvedValue(undefined);
    await commands.deleteReviewTag(id);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_call', {
      call: { method: 'delete', path: `/review-tags/${id}` },
    });
  });

  it('binds Player and Round review metadata to their exact public identities', async () => {
    const steamId = '76561198000000001';
    const demoId = '22222222-2222-4222-8222-222222222222';
    const player = {
      steam_id: steamId,
      comment: 'Anchor on B executes',
      tags: [],
      updated_at: '2026-08-14T01:01:00Z',
    };
    const round = {
      demo_id: demoId,
      source_sha256: 'a'.repeat(64),
      round: 13,
      comment: 'Late utility window',
      tags: [],
      updated_at: '2026-08-14T01:02:00Z',
    };
    invokeMock.mockResolvedValueOnce(player).mockResolvedValueOnce(round);

    await expect(commands.getPlayerReviewMetadata(steamId)).resolves.toEqual(player);
    await expect(commands.updateRoundReviewMetadata(demoId, 13, {
      comment: round.comment,
      tag_ids: [],
    })).resolves.toEqual(round);

    expect(invokeMock).toHaveBeenNthCalledWith(1, 'desktop_call', {
      call: { method: 'get', path: `/players/${steamId}/metadata` },
    });
    expect(invokeMock).toHaveBeenNthCalledWith(2, 'desktop_call', {
      call: {
        method: 'put',
        path: `/demos/${demoId}/rounds/13/metadata`,
        body: { comment: round.comment, tag_ids: [] },
      },
    });

    invokeMock.mockResolvedValue({ ...round, round: 14 });
    await expect(commands.getRoundReviewMetadata(demoId, 13)).rejects.toThrow(/current contract/i);
  });

  it('posts one explicit all-or-nothing Demo metadata batch', async () => {
    const first = '22222222-2222-4222-8222-222222222222';
    const second = '33333333-3333-4333-8333-333333333333';
    const update = {
      demo_ids: [first, second],
      set_match_source: true,
      match_source: 'esl' as const,
      add_tag_ids: ['44444444-4444-4444-8444-444444444444'],
      remove_tag_ids: [],
    };
    invokeMock.mockResolvedValue(update.demo_ids.map((demo_id) => ({
      demo_id,
      match_source: 'esl',
      comment: '',
      tags: [],
      updated_at: '2026-08-14T02:00:00Z',
    })));

    await expect(commands.updateDemoMetadataBatch(update)).resolves.toHaveLength(2);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_call', {
      call: { method: 'post', path: '/demos/metadata/batch', body: update },
    });
  });

  it('exports the full current Demo filter through the binary desktop bridge', async () => {
    invokeMock.mockResolvedValue(new Uint8Array([0x50, 0x4b]).buffer);

    await expect(commands.exportDemos('xlsx', {
      match_source: 'faceit',
      tag_id: '44444444-4444-4444-8444-444444444444',
      sort: 'updated_desc',
      page: 9,
      page_size: 20,
    })).resolves.toHaveProperty('byteLength', 2);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_binary', {
      path: '/demos/export?format=xlsx&match_source=faceit&tag_id=44444444-4444-4444-8444-444444444444&sort=updated_desc',
    });
  });

  it('executes the opaque server-side recording plan instead of resending queue items', async () => {
    invokeMock.mockResolvedValue({ job_id: 'job-1', status: 'queued' });

    await commands.executeRecordingPlan('project/unsafe id', 'plan/unsafe id');

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/projects/project%2Funsafe%20id/recording-plans/plan%2Funsafe%20id/execute',
        body: { offline_insecure_acknowledged: true },
      },
    });
  });

  it('sends a deterministic cross-match evidence query through the local dispatcher', async () => {
    invokeMock.mockResolvedValue({ items: [], total: 0, page: 1, page_size: 50, availability: {} });

    await commands.searchEvidence({
      q: ' FalleN ',
      event_family: 'kill',
      player: '76561198000000001',
      headshot: false,
      round: 20,
      page: 1,
      page_size: 50,
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/evidence/search?q=FalleN&event_family=kill&player=76561198000000001&headshot=false&round=20&page=1&page_size=50',
      },
    });
  });

  it('sends the exact scanned-directory player sort before pagination', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 2, page_size: 24,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });

    await commands.listPlayers({
      search: 'FalleN', page: 2, page_size: 24, sort: 'adr', direction: 'desc',
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players?search=FalleN&page=2&page_size=24&sort=adr&direction=desc',
      },
    });
  });

  it('rejects the retired runtime-scan player directory response', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 1, page_size: 24, scanned_demos: 3, scan_complete: true,
    });

    await expect(commands.listPlayers({
      page: 1, page_size: 24, sort: 'player', direction: 'asc',
    })).rejects.toThrow(/current contract/i);
  });

  it('rejects a profile response for a different requested player', async () => {
    invokeMock.mockResolvedValue({
      player: playerDirectoryItem('76561198000000002'),
      coverage: { projected_demos: 1, total_analyses: 1, projection_complete: true },
    });

    await expect(commands.getPlayer('76561198000000001')).rejects.toThrow(/requested exact player/i);
  });

  it('requests one ordered explicit player comparison', async () => {
    invokeMock.mockResolvedValue({
      players: [
        playerDirectoryItem('76561198000000001'),
        playerDirectoryItem('76561198000000002'),
      ],
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.comparePlayers(
      '76561198000000001',
      '76561198000000002',
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/compare?left=76561198000000001&right=76561198000000002',
      },
    });
  });

  it('rejects a comparison response whose tuple does not match the requested order', async () => {
    invokeMock.mockResolvedValue({
      players: [
        playerDirectoryItem('76561198000000002'),
        playerDirectoryItem('76561198000000001'),
      ],
      coverage: { projected_demos: 1, total_analyses: 1, projection_complete: true },
    });

    await expect(commands.comparePlayers(
      '76561198000000001',
      '76561198000000002',
    )).rejects.toThrow(/requested exact players/i);
  });

  it('requests one exact player match page with explicit paging', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [], total: 0, page: 2, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.listPlayerMatches(
      '76561198000000001',
      { page: 2, page_size: 20 },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/matches?page=2&page_size=20',
      },
    });
  });

  it('requests one exact player map page with explicit paging', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [], total: 0, page: 2, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.listPlayerMaps(
      '76561198000000001',
      { page: 2, page_size: 20 },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/maps?page=2&page_size=20',
      },
    });
  });

  it('requests an exact map-scoped player heatmap and binds the response identity', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      map_name: 'de_mirage',
      points: [],
      total: 0,
      maximum_points: 5000,
      complete: true,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    const controller = new AbortController();

    await commands.getPlayerHeatmap(
      '76561198000000001',
      { map: 'de_mirage', kind: 'all' },
      controller.signal,
    );

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/players/76561198000000001/heatmap?map=de_mirage&kind=all',
      },
    });

    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      map_name: 'de_anubis',
      points: [],
      total: 0,
      maximum_points: 5000,
      complete: true,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });
    await expect(commands.getPlayerHeatmap(
      '76561198000000001',
      { map: 'de_mirage', kind: 'kills' },
    )).rejects.toThrow(/requested exact map/i);
  });

  it('rejects a player match page bound to a different Steam identity', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000002',
      items: [], total: 0, page: 1, page_size: 20,
      coverage: { projected_demos: 3, total_analyses: 3, projection_complete: true },
    });

    await expect(commands.listPlayerMatches(
      '76561198000000001',
      { page: 1, page_size: 20 },
    )).rejects.toThrow(/requested exact player/i);
  });

  it('rejects player matches that substitute an import timestamp for the match date', async () => {
    invokeMock.mockResolvedValue({
      steam_id: '76561198000000001',
      items: [{
        demo_id: '23d5a6ee-23a4-43b7-8654-b48e1989e231',
        demo_name: 'Major Mirage',
        map_name: 'de_mirage',
        played_at: '2026-08-13T18:31:55Z',
        team: 'A',
        kills: 9,
        deaths: 14,
        assists: 6,
        headshots: 4,
        damage: 1_638,
        adr: 78,
        kill_death_ratio: 0.64,
      }],
      total: 1,
      page: 1,
      page_size: 20,
      scanned_demos: 1,
      scan_complete: true,
    });

    await expect(commands.listPlayerMatches(
      '76561198000000001',
      { page: 1, page_size: 20 },
    )).rejects.toThrow(/current contract/i);
  });

  it('persists annotations against an exact canonical evidence locator', async () => {
    invokeMock.mockResolvedValue({ id: 'annotation-1' });

    await commands.createEvidenceAnnotation({
      demo_id: 'demo-1',
      evidence_id: 'demo:demo-1/event:kill-7',
      round: 7,
      tick: 42_000,
      body: 'Hold the crossfire',
      tags: ['retake'],
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/evidence/annotations',
        body: {
          demo_id: 'demo-1', evidence_id: 'demo:demo-1/event:kill-7',
          round: 7, tick: 42_000, body: 'Hold the crossfire', tags: ['retake'],
        },
      },
    });
  });

  it('sends the current annotation filters through one server-side page request', async () => {
    invokeMock.mockResolvedValue({ items: [], total: 0, page: 2, page_size: 25 });

    await commands.listEvidenceAnnotations({
      q: '  late retake  ',
      tag: ' Utility ',
      demo_id: 'demo-1',
      evidence_id: ' demo:demo-1/event:kill-7 ',
      state: 'resolved',
      page: 2,
      page_size: 25,
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/evidence/annotations?q=late+retake&tag=Utility&demo_id=demo-1&evidence_id=demo%3Ademo-1%2Fevent%3Akill-7&state=resolved&page=2&page_size=25',
      },
    });
  });

  it('restores persisted active Match History downloads through the local dispatcher', async () => {
    invokeMock.mockResolvedValue([]);

    await commands.listActiveMatchDownloadJobs();

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: { method: 'get', path: '/match-history/downloads/active' },
    });
  });

  it('reads the persisted cross-workflow activity projection through one local request', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 2, page_size: 25,
      summary: { total: 0, active: 0, failed: 0, completed: 0, cancelled: 0 },
    });

    await commands.listActivities({
      search: 'FalleN', kind: 'recording', state: 'active', page: 2, page_size: 25,
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/activities?search=FalleN&kind=recording&state=active&page=2&page_size=25',
      },
    });
  });

  it('reads one exact activity by kind and durable job identity', async () => {
    const jobId = '11111111-1111-4111-8111-111111111111';
    const activity = {
      id: `export:${jobId}`,
      kind: 'export',
      subtype: 'editor',
      job_id: jobId,
      context_id: '22222222-2222-4222-8222-222222222222',
      project_id: null,
      subject: 'C:/exports/exact.mp4',
      status: 'completed',
      stage: null,
      progress_percent: 100,
      completed_units: null,
      total_units: null,
      unit: null,
      error: null,
      failure: null,
      created_at: '2026-08-13T01:00:00Z',
      updated_at: '2026-08-13T01:01:00Z',
      available_actions: ['open_outputs'],
    };
    invokeMock.mockResolvedValue(activity);

    await expect(commands.getActivity('export', jobId)).resolves.toEqual(activity);
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: `/activities/export/${jobId}`,
      },
    });
  });

  it('rejects a self-consistent activity returned for a different exact locator', async () => {
    const requestedId = '11111111-1111-4111-8111-111111111111';
    const otherId = '33333333-3333-4333-8333-333333333333';
    invokeMock.mockResolvedValue({
      id: `export:${otherId}`,
      kind: 'export',
      subtype: 'editor',
      job_id: otherId,
      context_id: '22222222-2222-4222-8222-222222222222',
      project_id: null,
      subject: 'C:/exports/other.mp4',
      status: 'completed',
      stage: null,
      progress_percent: 100,
      completed_units: null,
      total_units: null,
      unit: null,
      error: null,
      failure: null,
      created_at: '2026-08-13T01:00:00Z',
      updated_at: '2026-08-13T01:01:00Z',
      available_actions: ['open_outputs'],
    });

    await expect(commands.getActivity('export', requestedId)).rejects.toThrow('exact locator');
  });

  it('rejects an activity feed that widens the current wire shape', async () => {
    invokeMock.mockResolvedValue({
      items: [], total: 0, page: 1, page_size: 50,
      summary: { total: 0, active: 0, failed: 0, completed: 0, cancelled: 0 },
      legacy_cursor: null,
    });

    await expect(commands.listActivities()).rejects.toThrow('current contract');
  });

  it('keeps long-running state mutations attached to their native owner', async () => {
    vi.useFakeTimers();
    invokeMock.mockReturnValue(new Promise(() => undefined));
    let planSettled = false;
    let executeSettled = false;
    let preparationSettled = false;
    let analysisCancelSettled = false;

    void commands.createProjectRecordingPlan('project-1', 1).finally(() => { planSettled = true; });
    void commands.executeRecordingPlan('project-1', 'plan-1').finally(() => { executeSettled = true; });
    void commands.prepareManagedHlae().finally(() => { preparationSettled = true; });
    void commands.cancelAnalysisRun('run-1').finally(() => { analysisCancelSettled = true; });

    await vi.advanceTimersByTimeAsync(15 * 60_000 + 1);

    expect(planSettled).toBe(false);
    expect(executeSettled).toBe(false);
    expect(preparationSettled).toBe(false);
    expect(analysisCancelSettled).toBe(false);
    vi.clearAllTimers();
    vi.useRealTimers();
  });

  it('preserves structured desktop command failures', async () => {
    invokeMock.mockRejectedValue({
      status: 409,
      code: 'RUNTIME_BUSY',
      message: '录制服务正忙',
    });

    await expect(request('/recording/jobs/job-1')).rejects.toMatchObject({
      name: 'DesktopError',
      status: 409,
      code: 'RUNTIME_BUSY',
      message: '录制服务正忙',
    });
  });

  it('cancels stale UI work without falling back to fetch', async () => {
    invokeMock.mockReturnValue(new Promise(() => undefined));
    const controller = new AbortController();
    const pending = request('/health', { signal: controller.signal });
    controller.abort();

    await expect(pending).rejects.toMatchObject({ code: 'REQUEST_ABORTED' });
  });

  it('never invokes a native request whose owner signal is already aborted', async () => {
    const controller = new AbortController();
    controller.abort();

    await expect(request('/health', { signal: controller.signal }))
      .rejects.toMatchObject({ code: 'REQUEST_ABORTED' });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('starts one durable analysis run and returns its stable identity immediately', async () => {
    invokeMock.mockResolvedValue({
      id: 'run-1',
      demo_id: 'major-final-map',
      input_sha256: null,
      input_size: null,
      status: 'queued',
      stage: 'validating_input',
      error: null,
      error_code: null,
      created_at: '2026-08-13T01:00:00Z',
      updated_at: '2026-08-13T01:00:00Z',
    });

    await expect(commands.startAnalysisRun('major/final map')).resolves.toMatchObject({
      id: 'run-1',
      stage: 'validating_input',
    });
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/demos/major%2Ffinal%20map/analysis-runs',
      },
    });
  });

  it('reads active and exact analysis run details through their encoded identities', async () => {
    const detail = {
      run: {
        id: 'run-1', demo_id: 'demo-1', input_sha256: 'a'.repeat(64), input_size: 42,
        status: 'running', stage: 'parser_running', error: null, error_code: null,
        created_at: '2026-08-13T01:00:00Z', updated_at: '2026-08-13T01:01:00Z',
      },
      events: [{
        run_id: 'run-1', sequence: 0, stage: 'validating_input',
        message_code: 'input_validation_started', detail: null,
        created_at: '2026-08-13T01:00:00Z',
      }, {
        run_id: 'run-1', sequence: 1, stage: 'parser_queued',
        message_code: 'input_verified', detail: null,
        created_at: '2026-08-13T01:00:30Z',
      }, {
        run_id: 'run-1', sequence: 2, stage: 'parser_running',
        message_code: 'parser_started', detail: null,
        created_at: '2026-08-13T01:01:00Z',
      }],
      result_available: false,
    };
    invokeMock.mockResolvedValue(detail);

    await expect(commands.getActiveAnalysisRun('demo/1')).resolves.toEqual(detail);
    await expect(commands.getAnalysisRun('run-1')).resolves.toEqual(detail);

    expect(invokeMock.mock.calls[0]).toEqual(['desktop_call', {
      call: { method: 'get', path: '/demos/demo%2F1/analysis-runs/active' },
    }]);
    expect(invokeMock.mock.calls[1]).toEqual(['desktop_call', {
      call: { method: 'get', path: '/analysis-runs/run-1' },
    }]);
  });

  it('rejects an exact analysis detail returned for a different run identity', async () => {
    invokeMock.mockResolvedValue({
      run: {
        id: 'other-run', demo_id: 'demo-1', input_sha256: null, input_size: null,
        status: 'queued', stage: 'validating_input', error: null, error_code: null,
        created_at: '2026-08-13T01:00:00Z', updated_at: '2026-08-13T01:00:00Z',
      },
      events: [{
        run_id: 'other-run', sequence: 0, stage: 'validating_input',
        message_code: 'input_validation_started', detail: null,
        created_at: '2026-08-13T01:00:00Z',
      }],
      result_available: false,
    });

    await expect(commands.getAnalysisRun('requested-run')).rejects.toThrow('exact run');
  });

  it('cancels one exact analysis run and returns only its durable terminal detail', async () => {
    const detail = {
      run: {
        id: 'run/cancel', demo_id: 'demo-1', input_sha256: 'a'.repeat(64), input_size: 42,
        status: 'cancelled', stage: 'cancelled', error: null, error_code: null,
        created_at: '2026-08-13T01:00:00Z', updated_at: '2026-08-13T01:01:00Z',
      },
      events: [{
        run_id: 'run/cancel', sequence: 0, stage: 'validating_input',
        message_code: 'input_validation_started', detail: null,
        created_at: '2026-08-13T01:00:00Z',
      }, {
        run_id: 'run/cancel', sequence: 1, stage: 'cancelled',
        message_code: 'cancelled', detail: 'analysis_cancelled_by_user',
        created_at: '2026-08-13T01:01:00Z',
      }],
      result_available: false,
    };
    invokeMock.mockResolvedValue(detail);

    await expect(commands.cancelAnalysisRun('run/cancel')).resolves.toEqual(detail);
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: { method: 'post', path: '/analysis-runs/run%2Fcancel/cancel' },
    });
  });

  it('reads one demo lifecycle without starting analysis', async () => {
    invokeMock.mockResolvedValue({
      id: 'demo-1',
      path: 'D:\\Demos\\major.dem',
      file_name: 'major.dem',
      display_name: 'Major final',
      source: 'local',
      status: 'analyzing',
      map_name: null,
      match_date: null,
      duration_seconds: null,
      total_rounds: null,
      team_a_name: null,
      team_b_name: null,
      team_a_score: null,
      team_b_score: null,
      players: [],
      remark: '',
      content_sha256: null,
      file_size: 42,
      created_at: '2026-08-12T00:00:00Z',
      updated_at: '2026-08-12T00:00:01Z',
    });

    await expect(commands.getDemo('demo/1')).resolves.toMatchObject({
      id: 'demo-1',
      lifecycle_status: 'analyzing',
    });
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: { method: 'get', path: '/demos/demo%2F1' },
    });
  });

  it('sends the canonical server-side Library window without retired sort aliases', async () => {
    invokeMock.mockResolvedValue({ items: [], total: 137, page: 3, page_size: 20 });

    await commands.listDemos({
      search: 'm0NESY',
      map_name: 'de_mirage',
      status: 'indexing',
      sort: 'duration_desc',
      page: 3,
      page_size: 20,
    });

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'get',
        path: '/demos/compact?search=m0NESY&map_name=de_mirage&status=indexing&sort=duration_desc&page=3&page_size=20',
      },
    });
  });

  it('normalizes a stored analysis read through the same contract as a fresh analysis', async () => {
    invokeMock.mockResolvedValue(matchAnalysisRecord());

    await expect(commands.getAnalysis('demo-1')).resolves.toMatchObject({
      demo_id: 'demo-1',
      players: [{ id: '7656119', team: 'B', kill_death_ratio: 1.5 }],
    });
    const normalized = await commands.getAnalysis('demo-1');
    expect(normalized.players[0]).not.toHaveProperty('rating');
  });

  it('reads a completed analysis through its exact producer run identity', async () => {
    invokeMock.mockResolvedValue(matchAnalysisRecord());

    await expect(commands.getAnalysisRunResult('run/1')).resolves.toMatchObject({
      demo_id: 'demo-1',
      players: [{ id: '7656119' }],
    });
    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: { method: 'get', path: '/analysis-runs/run%2F1/result' },
    });
  });

  it('rejects an analysis wire without verified total ticks', async () => {
    const { verified_total_ticks: _verifiedTotalTicks, ...incomplete } = matchAnalysisRecord();
    invokeMock.mockResolvedValue(incomplete);

    await expect(commands.getAnalysis('demo-1')).rejects.toMatchObject({
      code: 'INVALID_ANALYSIS_CONTRACT',
    });
  });

  it('rejects an analysis wire without derived insights', async () => {
    const { insights: _insights, ...incomplete } = matchAnalysisRecord();
    invokeMock.mockResolvedValue(incomplete);

    await expect(commands.getAnalysis('demo-1')).rejects.toMatchObject({
      code: 'INVALID_ANALYSIS_CONTRACT',
    });
  });

  it('routes media only through the managed desktop protocol', () => {
    expect(desktopMediaUrl('/api/recorded-clips/clip-id/stream')).toMatch(
      /^(?:vibe-cs-media:\/\/localhost|http:\/\/vibe-cs-media\.localhost)\/recorded-clips\/clip-id\/stream$/,
    );
    expect(() => desktopMediaUrl('/recorded-clips/clip-id/stream')).toThrow(DesktopError);
    expect(() => desktopMediaUrl('https://evil.example/video.mp4')).toThrow(DesktopError);
  });

  it('loads replay only through the current bounded binary route', async () => {
    invokeMock.mockResolvedValue(new Uint8Array([1, 2, 3]).buffer);

    await commands.getReplayBinary('demo/id');

    expect(invokeMock).toHaveBeenCalledWith('desktop_binary', {
      path: '/demos/demo%2Fid/replay.bin',
    });
  });

  it('allows the map scene its own five minutes and 384 MiB, and no other binary', async () => {
    const sized = (mebibytes: number) => ({ byteLength: mebibytes * 1024 * 1024 }) as ArrayBuffer;
    invokeMock.mockResolvedValue(sized(384));
    await expect(commands.getMapSceneBinary('de/mirage')).resolves.toHaveProperty('byteLength', 384 * 1024 * 1024);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_binary', { path: '/source-assets/map-scene/de%2Fmirage' });
    await expect(commands.getReplayBinary('demo')).rejects.toMatchObject({ code: 'BINARY_TOO_LARGE' });
    invokeMock.mockResolvedValue(sized(128));
    await expect(commands.getMapLightProbesBinary('de/mirage')).resolves.toHaveProperty('byteLength', 128 * 1024 * 1024);
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_binary', { path: '/source-assets/map-light-probes/de%2Fmirage' });
    invokeMock.mockResolvedValue(sized(129));
    await expect(commands.getMapLightProbesBinary('de_mirage')).rejects.toMatchObject({ code: 'BINARY_TOO_LARGE' });
    invokeMock.mockResolvedValue(sized(385));
    await expect(commands.getMapSceneBinary('de_mirage')).rejects.toMatchObject({ code: 'BINARY_TOO_LARGE' });

    vi.useFakeTimers();
    try {
      invokeMock.mockReturnValue(new Promise(() => undefined));
      const scene = vi.fn();
      const replay = vi.fn();
      void commands.getMapSceneBinary('de_mirage').catch(scene);
      void commands.getReplayBinary('demo').catch(replay);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(replay).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(4 * 60_000 - 1);
      expect(scene).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(1);
      expect(scene).toHaveBeenCalledWith(expect.objectContaining({ code: 'REQUEST_ABORTED' }));
    } finally {
      vi.useRealTimers();
    }
  });

  it('loads dense replay through the exact producer replay route', async () => {
    invokeMock.mockResolvedValue(new Uint8Array([1, 2, 3]).buffer);

    await commands.getAnalysisRunReplayBinary('run/id');

    expect(invokeMock).toHaveBeenCalledWith('desktop_binary', {
      path: '/analysis-runs/run%2Fid/replay.bin',
    });
  });

  it('encodes bounded playback commands and explicit stop', async () => {
    invokeMock.mockResolvedValue({});

    await commands.preflightDemo('demo/id', { start_tick: 4_096, player: 'Player One', timescale: 0.5 });
    await commands.stopPlayback();

    expect(invokeMock.mock.calls[0]).toEqual(['desktop_call', {
      call: {
        method: 'post',
        path: '/demos/demo%2Fid/playback/preflight',
        body: { start_tick: 4_096, player: 'Player One', timescale: 0.5 },
      },
    }]);
    expect(invokeMock.mock.calls[1]).toEqual(['desktop_call', {
      call: { method: 'post', path: '/playback/stop', body: {} },
    }]);
  });

  it('keeps managed HLAE preparation behind the desktop command seam', async () => {
    invokeMock.mockResolvedValue([]);

    await commands.prepareManagedHlae();

    expect(invokeMock.mock.calls[0]).toEqual(['desktop_call', {
      call: { method: 'post', path: '/hlae/managed/prepare', body: {} },
    }]);
  });
});

describe('wire normalization', () => {
  it('normalizes persisted demos without leaking storage names into views', () => {
    const record: DemoRecord = {
      id: '0c34a82a-a176-4c88-9514-940245912866',
      path: 'D:\\Demos\\match.dem',
      file_name: 'match.dem',
      display_name: '周末训练',
      source: 'watch',
      status: 'analyzing',
      map_name: 'de_mirage',
      match_date: '2026-08-09T12:00:00Z',
      duration_seconds: 1980,
      total_rounds: 24,
      team_a_name: 'A',
      team_b_name: 'B',
      team_a_score: 13,
      team_b_score: 9,
      players: ['FalleN', 'm0NESY'],
      remark: '',
      content_sha256: null,
      file_size: 42,
      created_at: '2026-08-09T12:10:00Z',
      updated_at: '2026-08-09T12:11:00Z',
    };

    expect(normalizeDemo(record)).toMatchObject({
      path: 'D:\\Demos\\match.dem',
      filename: 'match.dem',
      score_team_a: 13,
      score_team_b: 9,
      team_a_name: 'A',
      team_b_name: 'B',
      status: 'parsing',
      players: ['FalleN', 'm0NESY'],
      updated_at: '2026-08-09T12:11:00Z',
    });
  });

  it('keeps an unknown Library match date nullable instead of substituting catalog time', () => {
    const record: DemoRecord = {
      id: '0c34a82a-a176-4c88-9514-940245912866',
      path: 'D:\\Demos\\match.dem',
      file_name: 'match.dem',
      display_name: 'Unknown date match',
      source: 'local',
      status: 'ready',
      map_name: 'de_mirage',
      match_date: null,
      duration_seconds: 1_980,
      total_rounds: 24,
      team_a_name: 'A',
      team_b_name: 'B',
      team_a_score: 13,
      team_b_score: 9,
      players: [],
      remark: '',
      content_sha256: null,
      file_size: 42,
      created_at: '2026-08-09T12:10:00Z',
      updated_at: '2026-08-09T12:11:00Z',
    };

    const normalized = normalizeDemo(record) as unknown as Record<string, unknown>;
    expect(normalized.match_date).toBeNull();
    expect(normalized.cataloged_at).toBe(record.created_at);
    expect(normalized).not.toHaveProperty('played_at');
  });

  it('rejects a demo wire that uses the retired player_names field', () => {
    const current: DemoRecord = {
      id: '0c34a82a-a176-4c88-9514-940245912866',
      path: 'D:\\Demos\\match.dem',
      file_name: 'match.dem',
      display_name: 'Match',
      source: 'local',
      status: 'ready',
      map_name: null,
      match_date: null,
      duration_seconds: null,
      total_rounds: null,
      team_a_name: null,
      team_b_name: null,
      team_a_score: null,
      team_b_score: null,
      players: [],
      remark: '',
      content_sha256: null,
      file_size: 42,
      created_at: '2026-08-09T12:10:00Z',
      updated_at: '2026-08-09T12:11:00Z',
    };
    const { players: _players, ...withoutPlayers } = current;
    const retired = { ...withoutPlayers, player_names: ['legacy-player'] };

    expect(() => normalizeDemo(retired as unknown as DemoRecord)).toThrowError(
      expect.objectContaining({ code: 'INVALID_DEMO_CONTRACT' }),
    );
  });

  it.each([
    ['A', 'A'], ['T', 'A'], ['TERRORIST', 'A'], ['2', 'A'],
    ['B', 'B'], ['CT', 'B'], ['COUNTER-TERRORIST', 'B'], ['3', 'B'],
  ] as const)('maps wire side %s to display team %s', (wire, expected) => {
    expect(normalizeSide(wire)).toBe(expected);
  });

  it('deletes one exact project through the local dispatcher', async () => {
    invokeMock.mockResolvedValue(undefined);

    await commands.deleteProject('project/unsafe id');

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'delete',
        path: '/projects/project%2Funsafe%20id',
      },
    });
  });

  it('does not guess an unknown team side', () => {
    expect(normalizeSide('spectator')).toBeNull();
  });

  it('dismisses one terminal activity through DELETE /activities/:kind/:id', async () => {
    invokeMock.mockResolvedValue(undefined);

    await commands.dismissActivity('analysis', '11111111-2222-4333-8444-555555555555');

    expect(invokeMock).toHaveBeenCalledWith('desktop_call', {
      call: {
        method: 'delete',
        path: '/activities/analysis/11111111-2222-4333-8444-555555555555',
      },
    });
  });

  it('clears terminal activities with or without a state filter', async () => {
    invokeMock.mockResolvedValue({ cleared: 3 });

    const allResult = await commands.clearActivities();
    expect(allResult).toEqual({ cleared: 3 });
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/activities/clear',
        body: {},
      },
    });

    invokeMock.mockResolvedValue({ cleared: 2 });
    const failedResult = await commands.clearActivities('failed');
    expect(failedResult).toEqual({ cleared: 2 });
    expect(invokeMock).toHaveBeenLastCalledWith('desktop_call', {
      call: {
        method: 'post',
        path: '/activities/clear',
        body: { state: 'failed' },
      },
    });
  });

  it('normalizes missing evidence_ids on reviewDemo responses to an empty array', async () => {
    invokeMock.mockResolvedValue({
      demo_id: 'demo-1',
      scope: 'match',
      player_id: null,
      tone: 'analytical',
      commentary: '复盘结论',
      evidence_sha256: 'a'.repeat(64),
      provider: 'openai',
      model: 'gpt-test',
      generated_at: '2026-08-15T10:00:00Z',
      cached: false,
    });

    const result = await commands.reviewDemo('demo-1', {
      scope: 'match',
      player_id: null,
      highlight_ids: [],
      tone: 'analytical',
    });

    expect(result.evidence_ids).toEqual([]);
    expect(result.highlight_ids).toEqual([]);
  });
});
