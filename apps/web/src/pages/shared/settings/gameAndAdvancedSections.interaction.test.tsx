/*
 * Interaction tests for 游戏与录制 and 高级与诊断 settings sections.
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AppConfig } from '../../../shared/desktop/dto';
import { AdvancedSection } from './AdvancedSection';
import { GameSection } from './GameSection';
import { CHECKS, CONFIG, loaded, renderSettingsSection as render } from './test/settingsHarness';

describe('游戏与录制', () => {
  it.each([
    ['前留白', 'pre_roll_seconds', 2],
    ['后留白', 'post_roll_seconds', 1.5],
  ] as const)('names %s distinctly and writes its own duration from the keyboard', async (label, field, seconds) => {
    const { written } = render(<GameSection />);
    const slider = await screen.findByRole('slider', { name: label });

    fireEvent.keyDown(slider, { key: 'ArrowRight' });
    fireEvent.keyUp(slider, { key: 'ArrowRight' });

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toEqual({
      ...CONFIG,
      recording: { ...CONFIG.recording, [field]: seconds },
    });
  });

  it('writes a voice policy as one value, not two flags', async () => {
    const { written } = render(<GameSection />);
    await loaded('语音');

    fireEvent.click(screen.getByRole('radio', { name: '全部静音' }));

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]?.recording.voice).toBe('muted');
    // The collapse (§10 note 5): there is no second flag to disagree with it.
    expect(written[0]?.recording).not.toHaveProperty('mute_voice');
  });

  it('toggles HUD without disturbing the radar', async () => {
    const { written } = render(<GameSection />);
    await loaded('HUD');

    fireEvent.click(screen.getByRole('switch', { name: 'HUD' }));

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]?.recording.show_hud).toBe(false);
    expect(written[0]?.recording.show_radar).toBe(true);
  });

  it('lists the encoder checks and says when they were taken', async () => {
    render(<GameSection />);
    await loaded('成品生成能力');
    await waitFor(() => {
      expect(document.body.textContent).toContain('需要配置');
      expect(document.body.textContent).not.toContain('未探测到编码器');
    });
    expect(document.body.textContent).toContain('需要配置');
    expect(document.body.textContent).not.toContain('未探测到编码器');
    expect(document.body.textContent).toContain('上次检查');
  });

  it('says the encoder block is empty rather than looking clean', async () => {
    // A block with no rows and no sentence reads as "everything is fine".
    render(<GameSection />, {
      quickCheck: () => Promise.resolve({ ...CHECKS, checks: [] }),
    });
    await loaded('成品生成能力');
    await waitFor(() => {
      expect(document.body.textContent).toContain('没有编码器项');
    });
  });

  it('prints a chosen CS2 path as the one the user chose, with the check beside it', async () => {
    render(<GameSection />);
    await loaded('CS2 位置');

    const readout = document.querySelector('[data-game-location]') as HTMLElement;
    expect(readout.getAttribute('data-game-location')).toBe('specified');
    expect(readout.textContent).toContain('手动指定');
    expect(readout.textContent).toContain(CONFIG.cs2_path);
    expect(readout.textContent).not.toContain('还没有');
  });

  it('prints a found install as found, never as 「还没有设置」 beside it', async () => {
    // Two sources, one line: the service discovered cs2.exe and the user chose
    // nothing, which used to read 「已找到 …cs2.exe」 over 「还没有设置」.
    render(<GameSection />, {
      getConfig: () => Promise.resolve({ ...CONFIG, cs2_path: '' }),
      quickCheck: () => Promise.resolve({
        ...CHECKS,
        checks: [{ kind: 'game', state: 'ready', label: 'CS2', detail: String.raw`E:\Steam\cs2.exe` }],
      }),
    });
    await loaded('CS2 位置');

    const readout = await waitFor(() => {
      const node = document.querySelector('[data-game-location="detected"]');
      expect(node).not.toBeNull();
      return node as HTMLElement;
    });
    expect(readout.textContent).toContain('自动检测到');
    expect(readout.textContent).toContain(String.raw`E:\Steam\cs2.exe`);
    expect(document.body.textContent).not.toContain('还没有设置');
  });

  it('says what to do when nothing is chosen and nothing was found', async () => {
    render(<GameSection />, {
      getConfig: () => Promise.resolve({ ...CONFIG, cs2_path: '' }),
      quickCheck: () => Promise.resolve({
        ...CHECKS,
        checks: [{ kind: 'game', state: 'missing', label: 'CS2', detail: 'CS2 was not found' }],
      }),
    });
    await loaded('CS2 位置');

    await waitFor(() => {
      expect(document.querySelector('[data-game-location="none"]')?.textContent).toContain('点「更改」');
    });
  });

  it('states 「更改仅影响之后的录制」 once, at the top', async () => {
    render(<GameSection />);
    await loaded('游戏');
    expect(document.body.textContent).toContain('更改仅影响之后的录制');
  });

  it('never writes a partial recording object', async () => {
    // The failure this guards is invisible: a section that spread only its own
    // fields would reset the FOVs and the resolution on every toggle.
    const spy = vi.fn((config: AppConfig) => Promise.resolve(config));
    render(<GameSection />, { updateConfig: spy });
    await loaded('雷达');

    fireEvent.click(screen.getByRole('switch', { name: '雷达' }));

    await waitFor(() => expect(spy).toHaveBeenCalled());
    const sent = spy.mock.calls[0]?.[0] as AppConfig;
    expect(sent.recording.camera_fov).toBe(90);
    expect(sent.recording.resolution).toBe('1920x1080');
    expect(sent.cs2_path).toBe(CONFIG.cs2_path);
  });
});

describe('高级与诊断', () => {
  /* This section reads more of the runtime and HLAE documents than the other
     three do — it *is* the diagnostics readout — so it needs fuller stubs. */
  const DIAGNOSTIC_STUBS = {
    runtimeState: () =>
      Promise.resolve({
        version: '0.4.2',
        runtime_session: 'idle',
        active_recording_job: null,
        data_dir: 'D:\\CS2',
      }),
    getHlaeStatus: () =>
      Promise.resolve({
        available: true,
        executable: 'D:\\hlae\\HLAE.exe',
        messages: [],
        automatic_launch_enabled: false,
      }),
  };

  it('localizes the known managed-capture safety boundary', async () => {
    render(<AdvancedSection />, {
      ...DIAGNOSTIC_STUBS,
      getHlaeStatus: () => Promise.resolve({
        available: true,
        executable: 'D:\\hlae\\HLAE.exe',
        automatic_launch_enabled: true,
        messages: [
          'Recording jobs launch a fresh managed HLAE and CS2 process for offline Demo playback with -insecure; proposal exports remain process-free',
        ],
      }),
    });

    expect(await screen.findByText('采集组件')).toBeTruthy();
    expect(document.body.textContent).not.toContain('Recording jobs launch');
    expect(document.body.textContent).not.toContain('proposal exports remain process-free');
  });

  it('names states and the runtime session in words, not wire enums', async () => {
    render(<AdvancedSection />, DIAGNOSTIC_STUBS);
    await loaded('运行状态');

    await waitFor(() => {
      expect(document.querySelector('[data-check="encoder"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-check="game"] [data-check-state]')?.textContent).toBe('就绪');
    expect(document.querySelector('[data-check="encoder"] [data-check-state]')?.textContent).toBe('缺失');
    expect(document.body.textContent).not.toMatch(/\bready\b|\bmissing\b/u);
    expect(document.querySelector('[data-runtime-session]')?.textContent).toBe('空闲');
    expect(document.body.textContent).not.toContain('idle');
  });

  it('labels the data directory, and reaches 恢复中心 and 使用引导', async () => {
    render(<AdvancedSection />, DIAGNOSTIC_STUBS);
    await loaded('运行状态');

    await waitFor(() => {
      expect(document.querySelector('[data-path]')).not.toBeNull();
    });
    expect(document.body.textContent).toContain('数据目录');
    expect(screen.getByRole('link', { name: '打开恢复中心' }).getAttribute('href')).toBe('/recovery');
    expect(screen.getByRole('link', { name: '打开使用引导' }).getAttribute('href')).toBe('/guide');
  });

  it('uses stacked cards matching the other settings sections', async () => {
    render(<AdvancedSection />, DIAGNOSTIC_STUBS);
    await loaded('运行状态');

    expect(document.querySelectorAll('[data-settings-layout="stacked"]')).toHaveLength(5);
  });

  it('renders bundled capture component version and missing state as a read-only readout', async () => {
    render(<AdvancedSection />, {
      ...DIAGNOSTIC_STUBS,
      getHlaeStatus: () => Promise.resolve({
        available: false,
        executable: null,
        managed_release: {
          version: 'v2.192.8',
          archive_sha256: 'a'.repeat(64),
          signing_fingerprint: '7707F418',
          prepared: false,
        },
        messages: ['bundled HLAE is missing'],
        automatic_launch_enabled: false,
      }),
    });

    await waitFor(() => {
      expect(document.querySelector('[data-hlae-version]')?.textContent).toBe('v2.192.8');
    });
    expect(document.querySelector('[data-setting-item="capture"]')?.textContent).toContain('缺失');
    expect(screen.queryByRole('button', { name: '准备采集组件' })).toBeNull();
  });

  it('writes a report and offers to locate it', async () => {
    const exportDiagnostics = vi.fn(() =>
      Promise.resolve({
        path: String.raw`D:\CS2\diagnostics\report-2026-08-17.json`,
        created_at: '2026-08-17T02:00:00.000Z',
        contains_secrets: false,
      }),
    );
    render(<AdvancedSection />, { ...DIAGNOSTIC_STUBS, exportDiagnostics });

    fireEvent.click(await screen.findByRole('button', { name: /^导出$/u }));

    await waitFor(() => expect(exportDiagnostics).toHaveBeenCalledTimes(1));
    // Queried by marker, not by text: `<Trans>` puts the interpolated path in
    // its own node, so the sentence is split across elements.
    const result = await waitFor(() => {
      const node = document.querySelector('[data-diagnostics-result]');
      expect(node).not.toBeNull();
      return node as HTMLElement;
    });
    // The path, because a filename the user never saw is not findable.
    expect(result.textContent).toContain('report-2026-08-17.json');
    expect(result.textContent).not.toContain('不含任何密钥');
    expect(screen.getByRole('button', { name: /定位文件/u })).not.toBeNull();
  });

  it('writes only the report path even when contains_secrets is true', async () => {
    const exportDiagnostics = vi.fn(() =>
      Promise.resolve({
        path: String.raw`D:\CS2\diagnostics\report.json`,
        created_at: '2026-08-17T02:00:00.000Z',
        contains_secrets: true,
      }),
    );
    render(<AdvancedSection />, { ...DIAGNOSTIC_STUBS, exportDiagnostics });

    fireEvent.click(await screen.findByRole('button', { name: /^导出$/u }));

    const result = await waitFor(() => {
      const node = document.querySelector('[data-diagnostics-result]');
      expect(node).not.toBeNull();
      return node as HTMLElement;
    });
    expect(result.textContent).toContain('report.json');
    expect(result.textContent).not.toContain('不含任何密钥');
  });

  it('offers a retry when the write fails', async () => {
    const exportDiagnostics = vi.fn(() => Promise.reject(new Error('disk full')));
    render(<AdvancedSection />, { ...DIAGNOSTIC_STUBS, exportDiagnostics });

    fireEvent.click(await screen.findByRole('button', { name: /^导出$/u }));

    await screen.findByRole('button', { name: /重试/u });
    expect(exportDiagnostics).toHaveBeenCalledTimes(1);
  });
});
