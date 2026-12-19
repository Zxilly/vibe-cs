import { afterEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { commands, normalizeDemo, normalizeSide } from './client';
import type { DemoRecord } from './dto';
import { matchAnalysisRecord } from './test/clientFixtures';

describe('desktop analysis, replay and playback client commands', () => {
  afterEach(() => {
    invokeMock.mockReset();
    vi.unstubAllGlobals();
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

  it('cancels one exact analysis run and returns its durable terminal detail', async () => {
    const detail = {
      run: {
        id: 'run/cancel', demo_id: 'demo-1', input_sha256: 'a'.repeat(64), input_size: 42,
        status: 'cancelled', stage: 'cancelled', error: null, error_code: null,
        created_at: '2026-08-13T01:00:00Z', updated_at: '2026-08-13T01:01:00Z',
      },
      events: [],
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

  it('sends the canonical server-side Library window', async () => {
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

  it('normalizes a stored analysis read', async () => {
    invokeMock.mockResolvedValue(matchAnalysisRecord());

    await expect(commands.getAnalysis('demo-1')).resolves.toMatchObject({
      demo_id: 'demo-1',
      players: [{ id: '7656119', team: 'B', kill_death_ratio: 1.5 }],
    });
  });

  it('loads replay only through the current bounded binary route', async () => {
    invokeMock.mockResolvedValue(new Uint8Array([1, 2, 3]).buffer);

    await commands.getReplayBinary('demo/id');

    expect(invokeMock).toHaveBeenCalledWith('desktop_binary', {
      path: '/demos/demo%2Fid/replay.bin',
    });
  });

  it('rejects oversized replay binaries above 128 MiB and aborts on timeout', async () => {
    const sized = (mebibytes: number) => ({ byteLength: mebibytes * 1024 * 1024 }) as ArrayBuffer;
    invokeMock.mockResolvedValue(sized(129));
    await expect(commands.getReplayBinary('demo')).rejects.toMatchObject({ code: 'BINARY_TOO_LARGE' });

    vi.useFakeTimers();
    try {
      invokeMock.mockReturnValue(new Promise(() => undefined));
      const replay = vi.fn();
      void commands.getReplayBinary('demo').catch(replay);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(replay).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(14 * 60_000);
      expect(replay).toHaveBeenCalledTimes(1);
      expect(replay).toHaveBeenCalledWith(expect.objectContaining({ code: 'REQUEST_ABORTED' }));
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps waiting for cold preview preparation but still honours cancellation', async () => {
    vi.useFakeTimers();
    try {
      invokeMock.mockReturnValue(new Promise(() => undefined));
      const caller = new AbortController();
      const failure = vi.fn();
      const pending = commands.getReplayBinary('demo', caller.signal).catch(failure);
      await vi.advanceTimersByTimeAsync(75_000);
      expect(failure).not.toHaveBeenCalled();
      caller.abort();
      await pending;
      expect(failure).toHaveBeenCalledWith(expect.objectContaining({ code: 'REQUEST_ABORTED' }));
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('encodes bounded playback commands and explicit stop', async () => {
    invokeMock.mockResolvedValue({});

    await commands.playDemo('demo/id', { start_tick: 4_096, player: 'Player One', timescale: 0.5 });
    await commands.stopPlayback();

    expect(invokeMock.mock.calls[0]).toEqual(['desktop_call', {
      call: {
        method: 'post',
        path: '/demos/demo%2Fid/play',
        body: { start_tick: 4_096, player: 'Player One', timescale: 0.5 },
      },
    }]);
    expect(invokeMock.mock.calls[1]).toEqual(['desktop_call', {
      call: { method: 'post', path: '/playback/stop', body: {} },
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

    const normalized = normalizeDemo(record);
    expect(normalized.match_date).toBeNull();
    expect(normalized.cataloged_at).toBe(record.created_at);
  });

  it.each([
    ['A', 'A'], ['T', 'A'], ['TERRORIST', 'A'], ['2', 'A'],
    ['B', 'B'], ['CT', 'B'], ['COUNTER-TERRORIST', 'B'], ['3', 'B'],
  ] as const)('maps wire side %s to display team %s', (wire, expected) => {
    expect(normalizeSide(wire)).toBe(expected);
  });

  it('does not guess an unknown team side', () => {
    expect(normalizeSide('spectator')).toBeNull();
  });
});
