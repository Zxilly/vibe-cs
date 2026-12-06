/*
 * Interaction tests for 恢复中心.
 *
 * Every action on this page destroys or overwrites something, so what is
 * asserted is the pair that makes it usable: **nothing happens without a
 * confirmation**, and **each card says what it will not touch**. The second is
 * not decoration — a user who has reached this page is worried about losing
 * work, and 「清理」 with no scope attached is unpressable.
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { RecoveryScan, RecoveryStatus } from '../../../shared/desktop/dto';
import { renderPage } from '../../../test/renderPage';
import { RecoveryPage } from './RecoveryPage';

const CLEAN: RecoveryStatus = { recovery_required: false, affected_files: [] };

/** Something to clean on both cards: the default, so the confirmation tests
 *  below find their buttons open. */
const SCAN: RecoveryScan = {
  staged: { files: 3, bytes: 1_262_000_000, scan_limited: false },
  missing: { records: 2, scan_limited: false },
};

const NOTHING_TO_CLEAN: RecoveryScan = {
  staged: { files: 0, bytes: 0, scan_limited: false },
  missing: { records: 0, scan_limited: false },
};

const DAMAGED: RecoveryStatus = {
  recovery_required: true,
  reason: '配置文件解析失败',
  backup_created_at: '2026-08-15T22:10:00.000Z',
  affected_files: ['D:\\CS2\\config.json'],
};

function render(overrides: Record<string, unknown> = {}) {
  const client: Record<string, unknown> = {
    recoveryStatus: () => Promise.resolve(CLEAN),
    scanRecoveryOutputs: () => Promise.resolve(SCAN),
    recoverConfiguration: () => Promise.resolve(CLEAN),
    cleanupStagedOutputs: () =>
      Promise.resolve({ inspected: 4, deleted: 3, failed: 0, scan_limited: false }),
    cleanupMissingOutputs: () => Promise.resolve({ inspected: 9, deleted: 2, scan_limited: false }),
    ...overrides,
  };
  renderPage({
    element: <RecoveryPage />,
    client,
  });
}

const confirm = () => document.querySelector('[data-dialog-action="confirm"]') as HTMLElement;

describe('what the page says before anything is pressed', () => {
  it('keeps cleanup unavailable until the scan has established its scope', async () => {
    let completeScan!: (value: RecoveryScan) => void;
    render({ scanRecoveryOutputs: () => new Promise<RecoveryScan>((resolve) => { completeScan = resolve; }) });
    const staged = screen.getByRole('button', { name: '清理暂存成片' });
    const missing = screen.getByRole('button', { name: '清理失效记录' });
    expect(staged.hasAttribute('disabled')).toBe(true);
    expect(missing.hasAttribute('disabled')).toBe(true);
    expect(document.querySelectorAll('[data-recovery-list] span.h-6.w-32.rounded-sm').length).toBeGreaterThanOrEqual(2);
    fireEvent.click(staged);
    expect(screen.queryByRole('dialog')).toBeNull();

    completeScan(SCAN);
    await waitFor(() => expect(staged.hasAttribute('disabled')).toBe(false));
    expect(missing.hasAttribute('disabled')).toBe(false);
  });

  it('keeps cleanup unavailable after a failed scan and offers a retry', async () => {
    render({ scanRecoveryOutputs: () => Promise.reject(new Error('scan unavailable')) });
    expect((await screen.findByRole('alert')).textContent).toContain('无法扫描清理范围');
    expect(screen.getByRole('button', { name: '清理暂存成片' }).hasAttribute('disabled')).toBe(true);
    expect(screen.getByRole('button', { name: '清理失效记录' }).hasAttribute('disabled')).toBe(true);
    expect(screen.getByRole('button', { name: '重试' })).toBeTruthy();
  });

  it('says the configuration is fine when it is, rather than staying silent', async () => {
    render();
    await waitFor(() => {
      expect(document.body.textContent).toContain('配置文件状态正常');
    });
    // …and the restore is refused, with that as its reason.
    const button = document.querySelector('[data-recovery-action="config"]');
    expect(button?.hasAttribute('disabled')).toBe(true);
  });

  it('names the damage and the affected files when there is some', async () => {
    render({ recoveryStatus: () => Promise.resolve(DAMAGED) });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-required]')).not.toBeNull();
    });
    expect(document.body.textContent).toContain('配置文件解析失败');
    expect(document.body.textContent).toContain('D:\\CS2\\config.json');
  });

  it('prints what each cleanup would remove before offering the button', async () => {
    render();
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-staged="3"]')).not.toBeNull();
    });
    const staged = document.querySelector('[data-recovery-staged="3"]');
    expect(staged?.textContent).toContain('3 个未完成的文件');
    expect(staged?.textContent).toContain('1.3 GB');
    expect(document.querySelector('[data-recovery-missing="2"]')?.textContent).toContain('2 条记录找不到文件');
    expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(false);
    expect(document.querySelector('[data-recovery-action="missing"]')?.hasAttribute('disabled')).toBe(false);
  });

  it('says nothing needs cleaning and keeps the buttons closed when the scan is empty', async () => {
    render({ scanRecoveryOutputs: () => Promise.resolve(NOTHING_TO_CLEAN) });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-staged="0"]')).not.toBeNull();
    });
    expect(document.body.textContent).toContain('暂存目录里没有未完成的文件');
    expect(document.body.textContent).toContain('所有记录都能找到文件');
    expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(true);
    expect(document.querySelector('[data-recovery-action="missing"]')?.hasAttribute('disabled')).toBe(true);
  });

  it('says the scan was partial rather than passing the count off as complete', async () => {
    render({
      scanRecoveryOutputs: () =>
        Promise.resolve({
          staged: { files: 200, bytes: 10, scan_limited: true },
          missing: { records: 0, scan_limited: false },
        } satisfies RecoveryScan),
    });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-staged="200"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-recovery-staged="200"]')?.textContent).toContain('只扫描了一部分');
  });

  it('states what each recovery action does concisely', async () => {
    render();
    await waitFor(() => {
      expect(document.body.textContent).toContain('将用上一次自动备份覆盖当前配置文件');
    });
    expect(document.body.textContent).toContain('删除录制或导出中断后留在暂存目录中的未完成文件');
    expect(document.body.textContent).toContain('此操作仅移除失效记录');
    expect(document.body.textContent).not.toContain('不会删除');
  });

  it('does not call a partial scan with zero findings fully clean', async () => {
    render({ scanRecoveryOutputs: async () => ({
      staged: { files: 0, bytes: 0, scan_limited: true },
      missing: { records: 0, scan_limited: true },
    }) });

    await screen.findByText('本次扫描未发现暂存文件，仅检查了部分内容');
    expect(screen.getByText('本次扫描未发现失效记录，仅检查了部分内容')).toBeTruthy();
    expect(screen.queryByText('暂存目录里没有未完成的文件')).toBeNull();
    expect(screen.queryByText('所有记录都能找到文件')).toBeNull();
  });

  it('groups all three narrowly scoped operations into comparable rows', async () => {
    render();
    await waitFor(() => expect(document.querySelector('[data-recovery-list]')).not.toBeNull());

    expect(document.querySelector('[data-recovery-list]')?.querySelectorAll(':scope > section')).toHaveLength(3);
    expect(screen.queryByRole('link', { name: '‹ 设置与诊断' })).toBeNull();
  });
});

describe('every action takes a confirmation', () => {
  it('does not clean staged outputs until confirmed', async () => {
    const cleanupStagedOutputs = vi.fn(() =>
      Promise.resolve({ inspected: 4, deleted: 3, failed: 0, scan_limited: false }),
    );
    render({ cleanupStagedOutputs });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(false);
    });

    fireEvent.click(document.querySelector('[data-recovery-action="staged"]') as HTMLElement);
    expect(cleanupStagedOutputs).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('清理未完成的暂存成品文件？');

    fireEvent.click(confirm());
    await waitFor(() => expect(cleanupStagedOutputs).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/已清理 3 个暂存文件/u)).toBeTruthy();
  });

  it('does not restore the configuration until confirmed', async () => {
    const recoverConfiguration = vi.fn(() => Promise.resolve(DAMAGED));
    render({ recoveryStatus: () => Promise.resolve(DAMAGED), recoverConfiguration });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-required]')).not.toBeNull();
    });

    fireEvent.click(document.querySelector('[data-recovery-action="config"]') as HTMLElement);
    expect(recoverConfiguration).not.toHaveBeenCalled();
    // The dialog says what is lost, not just what is done.
    expect(document.body.textContent).toContain('备份之后的设置改动会丢失');

    fireEvent.click(confirm());
    await waitFor(() => expect(recoverConfiguration).toHaveBeenCalledTimes(1));
  });

  it('sweeps every output kind, unlike the library’s own cleanup', async () => {
    const cleanupMissingOutputs = vi.fn(() =>
      Promise.resolve({ inspected: 9, deleted: 2, scan_limited: false }),
    );
    render({ cleanupMissingOutputs });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-action="missing"]')?.hasAttribute('disabled')).toBe(false);
    });

    fireEvent.click(document.querySelector('[data-recovery-action="missing"]') as HTMLElement);
    fireEvent.click(confirm());

    await waitFor(() => expect(cleanupMissingOutputs).toHaveBeenCalledWith(undefined));
  });
});

describe('what a cleanup reports', () => {
  it('says how many it could not delete rather than only the successes', async () => {
    // A cleanup that left three locked files has not cleaned up, and reporting
    // only `deleted` would have the user pressing the button again.
    render({
      cleanupStagedOutputs: () =>
        Promise.resolve({ inspected: 7, deleted: 4, failed: 3, scan_limited: false }),
    });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(false);
    });

    fireEvent.click(document.querySelector('[data-recovery-action="staged"]') as HTMLElement);
    fireEvent.click(confirm());

    await waitFor(() => {
      expect(document.querySelector('[data-recovery-result]')?.textContent).toContain('3 个文件未能删除');
    });
  });

  it('says the sweep was partial rather than implying it finished', async () => {
    render({
      cleanupMissingOutputs: () => Promise.resolve({ inspected: 9, deleted: 2, scan_limited: true }),
    });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-action="missing"]')?.hasAttribute('disabled')).toBe(false);
    });

    fireEvent.click(document.querySelector('[data-recovery-action="missing"]') as HTMLElement);
    fireEvent.click(confirm());

    await waitFor(() => {
      expect(document.body.textContent).toContain('只扫描了一部分');
    });
  });

  it('rescans after a cleanup so the count and the button follow the result', async () => {
    let scans = 0;
    render({
      scanRecoveryOutputs: () => {
        scans += 1;
        return Promise.resolve(scans === 1 ? SCAN : NOTHING_TO_CLEAN);
      },
    });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-staged="3"]')).not.toBeNull();
    });

    fireEvent.click(document.querySelector('[data-recovery-action="staged"]') as HTMLElement);
    fireEvent.click(confirm());

    await waitFor(() => {
      expect(document.querySelector('[data-recovery-staged="0"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(true);
    expect(document.querySelector('[data-recovery-result]')?.textContent).toContain('已清理 3 个暂存文件');
  });

  it('says nothing needed cleaning rather than nothing at all', async () => {
    render({
      cleanupStagedOutputs: () =>
        Promise.resolve({ inspected: 0, deleted: 0, failed: 0, scan_limited: false }),
    });
    await waitFor(() => {
      expect(document.querySelector('[data-recovery-action="staged"]')?.hasAttribute('disabled')).toBe(false);
    });

    fireEvent.click(document.querySelector('[data-recovery-action="staged"]') as HTMLElement);
    fireEvent.click(confirm());

    await waitFor(() => {
      expect(document.body.textContent).toContain('没有需要清理的暂存文件');
    });
  });
});
