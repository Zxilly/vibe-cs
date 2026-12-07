/*
 * `interaction` project — 「02 Demo 资料库」 Inspector interactions.
 */

import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';

import { COLLAPSE_BREAKPOINT_PX } from '../../../design/layout';
import { stubMatchMedia, type MatchMediaStub } from '../../../design/layout/collapse.testing';
import {
  CONFIG_FIXTURE,
  DEMO_FIXTURE,
  TAG_FIXTURE,
  WATCH_FIXTURE,
  demoPage,
  makeDemo,
  recorder,
  renderLibrary,
} from './test/renderLibrary';

const ONLINE = {
  demos: demoPage([DEMO_FIXTURE]),
  watch: WATCH_FIXTURE,
  tags: [TAG_FIXTURE],
  config: CONFIG_FIXTURE,
} as const;

let media: MatchMediaStub | null = null;

afterEach(() => {
  media?.restore();
  media = null;
});

describe('the Inspector', () => {
  it('follows the active row', async () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });

    await waitFor(() => {
      expect(document.querySelector('[data-inspector="docked"]')?.textContent).toContain(
        'aurora-meridian-mirage.dem',
      );
    });
    expect(document.querySelector('[data-inspector="docked"]')?.textContent).not.toContain(
      '在左侧选一场比赛',
    );
  });

  it('labels the score and the duration so two clocks do not sit side by side', async () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });

    const inspector = () => document.querySelector('[data-inspector="docked"]')?.textContent ?? '';
    await waitFor(() => {
      expect(inspector()).toContain('Aurora 13 : 11 Meridian');
    });
    expect(inspector()).toContain('时长 41:02');
    expect(inspector()).toContain('24 回合');
  });

  it('names the primary action for the job — the workspace, by default', async () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });
    expect(await screen.findByRole('button', { name: '打开比赛工作区' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '从 Demo 创建剪辑' })).toBeNull();
  });

  it('names the primary action for the job — clips, when a project sent the user here', async () => {
    renderLibrary({ at: '/library?project=project-1', seed: { ...ONLINE, detail: DEMO_FIXTURE } });
    expect(await screen.findByRole('button', { name: '从 Demo 创建剪辑' })).toBeTruthy();
  });

  it('offers 查看分析进度 while a run is on, where a disabled 开始分析 used to stand', async () => {
    const analysing = { ...DEMO_FIXTURE, lifecycle_status: 'analyzing' as const };
    renderLibrary({ seed: { ...ONLINE, demos: demoPage([analysing]), detail: analysing } });

    const view = await screen.findByRole('button', { name: '查看分析进度' });
    expect(screen.queryByRole('button', { name: '开始分析' })).toBeNull();
    // The row's 查看进度 and the inspector both carry the Demo into the task center.
    expect(screen.getAllByRole('link', { name: '查看进度' })[0]?.getAttribute('href')).toBe('/tasks?demo=demo-a');
    fireEvent.click(view);
    await waitFor(() => {
      expect(document.querySelector('[data-tasks]')?.getAttribute('data-search')).toBe('?demo=demo-a');
    });
  });

  it('marks a failed run as a second attempt and points at where its reason lives', async () => {
    const failed = { ...DEMO_FIXTURE, lifecycle_status: 'failed' as const };
    renderLibrary({ seed: { ...ONLINE, demos: demoPage([failed]), detail: failed } });

    const retries = await screen.findAllByRole('button', { name: '重新分析' });
    expect(screen.queryByRole('button', { name: '开始分析' })).toBeNull();
    expect(screen.getByText('上次分析没有完成，回合与回放暂不可用。')).toBeTruthy();
    expect(retries.length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole('button', { name: '查看失败原因' }));
    await waitFor(() => {
      expect(document.querySelector('[data-tasks]')?.getAttribute('data-search')).toBe('?demo=demo-a');
    });
  });

  it('says why 定位文件 cannot run without the desktop shell', async () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });
    const locate = await screen.findByRole('button', { name: '定位文件' });
    expect((locate as HTMLButtonElement).disabled).toBe(true);
    expect(locate.getAttribute('aria-describedby')).not.toBeNull();
    expect(document.body.textContent).toContain('这个动作需要桌面应用');
  });

  it('reveals the file through the shell', async () => {
    const reveal = recorder(true);
    renderLibrary({
      seed: { ...ONLINE, detail: DEMO_FIXTURE },
      shell: { available: true, reveal: reveal.call },
    });
    fireEvent.click(await screen.findByRole('button', { name: '定位文件' }));
    await waitFor(() => {
      expect(reveal.calls()).toBe(1);
    });
    expect(reveal.lastArgs()[0]).toBe(DEMO_FIXTURE.path);
  });

  it('folds into the summary strip below the §8 breakpoint, keeping its main action', async () => {
    media = stubMatchMedia(COLLAPSE_BREAKPOINT_PX + 200);
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });

    fireEvent.click(screen.getAllByText('Aurora vs Meridian')[0]!);
    expect(document.querySelector('[data-inspector="docked"]')).not.toBeNull();

    // 1100 × 700 — §8 rule 2: 「右侧 Inspector 不再常驻，收成底部选中摘要 + 抽屉」.
    act(() => {
      media?.setWidth(COLLAPSE_BREAKPOINT_PX);
    });

    await waitFor(() => {
      expect(document.querySelector('[data-inspector="summary"]')).not.toBeNull();
    });
    expect(document.querySelector('[data-inspector="docked"]')).toBeNull();

    const strip = document.querySelector('[data-inspector="summary"]');
    // 46px — `--h-bar`, the token §3.4 merges the artboard's 44 into.
    expect(strip?.className).toContain('h-[var(--h-bar)]');
    expect(strip?.textContent).toContain('选中 Aurora vs Meridian');
    // The main action stays on the strip — 主动作不进溢出菜单, at any width.
    expect(document.querySelector('[data-inspector-summary-actions]')?.textContent).toContain(
      '打开比赛工作区',
    );

    fireEvent.click(screen.getByRole('button', { name: '详情' }));
    await waitFor(() => {
      expect(document.querySelector('[data-inspector="drawer"]')).not.toBeNull();
    });
  });

  it('lets users collapse and re-expand the docked inspector for full-width table scanning', () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });

    expect(document.querySelector('[data-inspector="docked"]')).not.toBeNull();
    const collapse = screen.getByRole('button', { name: '收起比赛详情' });
    expect(collapse.getAttribute('aria-pressed')).toBe('true');

    fireEvent.click(collapse);
    expect(document.querySelector('[data-inspector="docked"]')).toBeNull();

    const expand = screen.getByRole('button', { name: '展开比赛详情' });
    expect(expand.getAttribute('aria-pressed')).toBe('false');

    fireEvent.click(expand);
    expect(document.querySelector('[data-inspector="docked"]')).not.toBeNull();
  });

  it('keeps 删除记录 accessible as a calm ghost action in the inspector footer and opens confirmation', async () => {
    renderLibrary({ seed: { ...ONLINE, detail: DEMO_FIXTURE } });

    const inspector = document.querySelector('[data-inspector="docked"]') as HTMLElement;
    const delButton = within(inspector).getByRole('button', { name: '删除记录' });
    expect(delButton.className).not.toContain('bg-fail ');
    expect(delButton.className).toContain('text-fail-text');

    fireEvent.click(delButton);
    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('删除 1 条记录？')).toBeTruthy();
  });

  it('opens the match workspace when double-clicking a ready row, but ignores non-ready rows and checkboxes', async () => {
    const unanalysed = makeDemo(1, { lifecycle_status: 'discovered' });
    renderLibrary({
      at: '/library?project=project-dbl',
      seed: { ...ONLINE, demos: demoPage([DEMO_FIXTURE, unanalysed]), detail: DEMO_FIXTURE },
    });

    // Double-clicking a non-ready row must not navigate.
    fireEvent.doubleClick(document.querySelector(`[data-row-id="${unanalysed.id}"]`) as HTMLElement);
    expect(document.querySelector('[data-workspace]')).toBeNull();

    // Double-clicking the selection checkbox must not navigate either.
    fireEvent.doubleClick(screen.getByRole('checkbox', { name: `选择 ${DEMO_FIXTURE.display_name}` }));
    expect(document.querySelector('[data-workspace]')).toBeNull();

    // Double-clicking the ready row opens its workspace and carries `?project=`.
    fireEvent.doubleClick(document.querySelector(`[data-row-id="${DEMO_FIXTURE.id}"]`) as HTMLElement);
    await waitFor(() => {
      expect(document.querySelector('[data-workspace]')).not.toBeNull();
    });
    expect(document.querySelector('[data-library-location]')?.textContent).toBe(
      `/match/${DEMO_FIXTURE.id}?view=replay&project=project-dbl`,
    );
  });
});
