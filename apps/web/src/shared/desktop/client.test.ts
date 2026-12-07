import { afterEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { DesktopError, commands, desktopMediaUrl, request } from './client';
import type { AppConfig } from './dto';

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
    let analysisCancelSettled = false;

    void commands.createProjectRecordingPlan('project-1', 1).finally(() => { planSettled = true; });
    void commands.executeRecordingPlan('project-1', 'plan-1').finally(() => { executeSettled = true; });
    void commands.cancelAnalysisRun('run-1').finally(() => { analysisCancelSettled = true; });

    await vi.advanceTimersByTimeAsync(15 * 60_000 + 1);

    expect(planSettled).toBe(false);
    expect(executeSettled).toBe(false);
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

  it('routes media only through the managed desktop protocol', () => {
    expect(desktopMediaUrl('/api/recorded-clips/clip-id/stream')).toMatch(
      /^(?:vibe-cs-media:\/\/localhost|http:\/\/vibe-cs-media\.localhost)\/recorded-clips\/clip-id\/stream$/,
    );
    expect(() => desktopMediaUrl('/recorded-clips/clip-id/stream')).toThrow(DesktopError);
    expect(() => desktopMediaUrl('https://evil.example/video.mp4')).toThrow(DesktopError);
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
});
