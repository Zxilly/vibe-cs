/*
 * `interaction` project — 「02 Demo 资料库」, driven.
 *
 * What can only be shown by acting on the page: the two views actually switch,
 * a selection actually caps at 12, the Inspector actually folds at the §8
 * breakpoint, a blocked action actually refuses to fire, and a row action
 * actually reaches the bridge.
 *
 * No real IPC. The bridge is a stub injected through `DesktopClientProvider`,
 * and the reads arrive pre-seeded in the cache so a test asserts on the write
 * it triggered rather than on a fetch waterfall.
 *
 * `fireEvent` rather than `user-event`, matching every other interaction test
 * in the workspace (`user-event` is not a dependency). The one place it
 * matters — 「a disabled action must not fire」 — uses the element's own
 * `.click()`, which the HTML spec makes a no-op on a disabled control, so the
 * assertion is about the button and not about the test helper.
 */

import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { COLLAPSE_BREAKPOINT_PX } from '../../../design/layout';
import { stubMatchMedia, type MatchMediaStub } from '../../../design/layout/collapse.testing';
import type { AnalysisRun } from '../../../shared/desktop/dto';
import {
  CONFIG_FIXTURE,
  DEMO_FIXTURE,
  METADATA_FIXTURE,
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

describe('library acquisition and layout views', () => {
  it('switches to the card grid, and the table goes away', async () => {
    renderLibrary({ seed: ONLINE });

    expect(document.querySelector('[data-library-table]')).not.toBeNull();

    fireEvent.click(screen.getByRole('radio', { name: '卡片' }));

    await waitFor(() => {
      expect(document.querySelector('[data-library-cards]')).not.toBeNull();
    });
    expect(document.querySelector('[data-library-table]')).toBeNull();
  });

  it('treats Steam as an acquisition entry, not a peer view tab', () => {
    renderLibrary({ seed: ONLINE });

    expect(screen.queryByRole('radiogroup', { name: '素材视图' })).toBeNull();
    expect(screen.getByRole('button', { name: 'Steam 下载' })).toBeTruthy();
    expect(screen.getByRole('radiogroup', { name: '视图' })).toBeTruthy();
  });

  it('opens Steam downloads inside the same library route', async () => {
    renderLibrary({
      at: '/library?view=steam',
      seed: ONLINE,
      client: {
        listMatchHistory: () => Promise.resolve({ items: [], total: 0, page: 1, page_size: 50 }),
        listActiveMatchDownloadJobs: () => Promise.resolve([]),
      },
    });

    expect(await screen.findByRole('heading', { name: 'Steam 下载' })).toBeTruthy();
    expect(document.querySelector('[data-steam-library]')).not.toBeNull();
    expect(document.querySelectorAll('[data-toolbar]')).toHaveLength(1);
    expect(screen.queryByRole('radiogroup', { name: '素材视图' })).toBeNull();
    expect(screen.queryByRole('link', { name: /‹ Demo 资料库/u })).toBeNull();
    expect(screen.getByRole('button', { name: '返回 Demo 资料库' })).toBeTruthy();
  });

  it('folds Steam 下载 and 监听目录 into 更多 when collapsed, keeping 视图 and 导入 Demo inline', async () => {
    media = stubMatchMedia(COLLAPSE_BREAKPOINT_PX);
    renderLibrary({ seed: ONLINE });

    expect(screen.getByRole('radiogroup', { name: '视图' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '导入 Demo' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Steam 下载' })).toBeNull();
    expect(screen.queryByRole('button', { name: '监听目录' })).toBeNull();

    fireEvent.pointerDown(screen.getByRole('button', { name: '更多操作' }), { button: 0, ctrlKey: false });
    const menu = await screen.findByRole('menu', { name: '更多操作' });
    expect(within(menu).getByRole('menuitem', { name: 'Steam 下载' })).toBeTruthy();
    expect(within(menu).getByRole('menuitem', { name: '监听目录' })).toBeTruthy();
  });

  it('auto-hides lower-priority columns in narrow table panes so 状态 and row actions stay visible', async () => {
    const originalRO = globalThis.ResizeObserver;
    let triggerResize: ((width: number) => void) | null = null;
    class MockResizeObserver {
      readonly #cb: ResizeObserverCallback;
      constructor(cb: ResizeObserverCallback) {
        this.#cb = cb;
      }
      observe(target: Element) {
        triggerResize = (width: number) => {
          this.#cb(
            [{ target, contentRect: { width } as DOMRectReadOnly } as ResizeObserverEntry],
            this,
          );
        };
      }
      unobserve() {}
      disconnect() {}
    }
    globalThis.ResizeObserver = MockResizeObserver;
    try {
      renderLibrary({ seed: ONLINE });
      expect(screen.getByRole('columnheader', { name: '来源' })).toBeTruthy();
      expect(screen.getByRole('columnheader', { name: '时长' })).toBeTruthy();

      act(() => {
        triggerResize?.(684);
      });

      await waitFor(() => {
        expect(screen.queryByRole('columnheader', { name: '来源' })).toBeNull();
        expect(screen.queryByRole('columnheader', { name: '时长' })).toBeNull();
      });
      expect(screen.getByRole('columnheader', { name: '状态' })).toBeTruthy();
      expect(screen.getByRole('link', { name: '打开' })).toBeTruthy();

      act(() => {
        triggerResize?.(844);
      });

      await waitFor(() => {
        expect(screen.getByRole('columnheader', { name: '来源' })).toBeTruthy();
        expect(screen.getByRole('columnheader', { name: '时长' })).toBeTruthy();
      });
    } finally {
      globalThis.ResizeObserver = originalRO;
    }
  });
});

describe('the selection', () => {
  it('replaces the pager with the artboard’s accent strip', () => {
    renderLibrary({ seed: ONLINE });

    expect(screen.getByRole('navigation', { name: '分页' })).toBeTruthy();

    fireEvent.click(screen.getByRole('checkbox', { name: '选择 Aurora vs Meridian' }));

    const bar = document.querySelector('[data-selection-bar]');
    expect(bar).not.toBeNull();
    expect(bar?.textContent).toContain('已选 1 场 · 上限 12 场');
    expect(bar?.textContent).toContain('分析选中的 1 场');
    expect(screen.queryByRole('navigation', { name: '分页' })).toBeNull();
  });

  it('caps at 12 and disables the thirteenth box rather than hiding it (§8)', () => {
    renderLibrary({
      seed: {
        ...ONLINE,
        demos: demoPage(Array.from({ length: 13 }, (_, index) => makeDemo(index))),
      },
    });

    const boxes = screen
      .getAllByRole('checkbox')
      .filter((box) => box.getAttribute('aria-label')?.startsWith('选择') === true);
    expect(boxes).toHaveLength(13);

    for (const box of boxes.slice(0, 12)) {
      fireEvent.click(box);
    }

    const last = boxes[12] as HTMLInputElement | undefined;
    expect(last?.disabled).toBe(true);
    expect(last?.isConnected).toBe(true);
  });

  it('starts an analysis for exactly the rows that are checked', async () => {
    // A whole `AnalysisRun`, not `{id}`: the stub is typed against the real
    // command signature, so an incomplete answer here would be a lie the test
    // could not catch at the call site.
    const start = recorder<AnalysisRun>({
      id: 'run-1',
      demo_id: 'demo-0',
      input_sha256: null,
      input_size: null,
      status: 'running',
      stage: 'parser_running',
      error: null,
      error_code: null,
      created_at: '2026-08-15T09:00:00Z',
      updated_at: '2026-08-15T09:00:00Z',
    });
    renderLibrary({
      seed: { ...ONLINE, demos: demoPage([makeDemo(0), makeDemo(1)]) },
      client: { startAnalysisRun: start.call, listDemos: () => Promise.resolve(demoPage([])) },
    });

    fireEvent.click(screen.getByRole('checkbox', { name: '选择 Aurora vs Meridian · 第 1 场' }));
    fireEvent.click(screen.getByRole('button', { name: /分析选中的 1 场/u }));

    await waitFor(() => {
      expect(start.calls()).toBe(1);
    });
    expect(start.lastArgs()[0]).toBe('demo-0');
  });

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

describe('sorting and paging', () => {
  it('sorts through the address, so the order is shareable', async () => {
    const list = recorder(demoPage([DEMO_FIXTURE]));
    renderLibrary({ seed: ONLINE, client: { listDemos: list.call } });

    // Scoped to the table: the filter strip has a 「地图」 disclosure too, and
    // the two are different affordances that happen to share a word.
    fireEvent.click(within(screen.getByRole('table')).getByRole('button', { name: '地图' }));

    await waitFor(() => {
      expect(list.calls()).toBeGreaterThan(0);
    });
    expect(list.lastArgs()[0]).toMatchObject({ sort: 'map_asc' });
  });

  it('walks to the next page and asks the bridge for it', async () => {
    const list = recorder(demoPage([DEMO_FIXTURE], 248, 2));
    renderLibrary({
      seed: {
        ...ONLINE,
        demos: demoPage(Array.from({ length: 20 }, (_, index) => makeDemo(index)), 248),
      },
      client: { listDemos: list.call },
    });

    fireEvent.click(screen.getByRole('button', { name: '下一页' }));

    await waitFor(() => {
      expect(list.calls()).toBeGreaterThan(0);
    });
    expect(list.lastArgs()[0]).toMatchObject({ page: 2, page_size: 20 });
  });
});

describe('the filter strip', () => {
  it('narrows by tag through the address and resets to page 1', async () => {
    const list = recorder(demoPage([]));
    renderLibrary({ at: '/library?page=4', seed: ONLINE, client: { listDemos: list.call } });

    // Radix opens a dropdown on the press, not on the click.
    fireEvent.pointerDown(screen.getByRole('button', { name: '标签' }), { button: 0, ctrlKey: false });
    fireEvent.click(
      within(await screen.findByRole('menu', { name: '标签' })).getByRole('menuitem', { name: '待剪素材' }),
    );

    await waitFor(() => {
      expect(list.calls()).toBeGreaterThan(0);
    });
    expect(list.lastArgs()[0]).toMatchObject({ tag_id: 'tag-1', page: 1 });
  });

  it('keeps every map of the catalogue in the 地图 menu after one is picked', async () => {
    renderLibrary({
      at: '/library?map=de_mirage',
      seed: { ...ONLINE, maps: ['de_ancient', 'de_inferno', 'de_mirage'] },
      client: { listDemos: () => Promise.resolve(demoPage([])) },
    });

    // The table's sort header is also a button named 地图; the chip is the one
    // on the filter strip.
    const strip = document.querySelector('[data-library-filters]') as HTMLElement;
    fireEvent.pointerDown(within(strip).getByRole('button', { name: '地图' }), { button: 0, ctrlKey: false });
    const menu = await screen.findByRole('menu', { name: '地图' });
    expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual([
      '全部',
      'Ancient',
      'Inferno',
      'Mirage',
    ]);
  });

  it('exports the current query through the shell’s save dialog', async () => {
    const exportDemos = recorder(new TextEncoder().encode('{"demos":[]}').buffer);
    const saveBytes = recorder('D:\\exports\\demo-library.json');
    renderLibrary({
      at: '/library?map=de_mirage',
      seed: ONLINE,
      client: { exportDemos: exportDemos.call, listDemos: () => Promise.resolve(demoPage([])) },
      shell: { available: true, saveBytes: saveBytes.call },
    });

    fireEvent.click(screen.getByRole('button', { name: '导出元数据' }));

    await waitFor(() => {
      expect(saveBytes.calls()).toBe(1);
    });
    expect(exportDemos.lastArgs()[0]).toBe('json');
    expect(exportDemos.lastArgs()[1]).toMatchObject({ map_name: 'de_mirage' });
    expect(saveBytes.lastArgs()[0]).toMatchObject({ filters: [{ extensions: ['json'] }] });
  });

  it('disables 导出元数据 with its reason where there is no shell to save a file', () => {
    renderLibrary({ seed: ONLINE });
    const button = screen.getByRole<HTMLButtonElement>('button', { name: '导出元数据' });
    expect(button.disabled).toBe(true);
    expect(document.body.textContent).toContain('这个动作需要桌面应用');
    expect(document.body.textContent).not.toContain('暂不支持');
  });

  it('disables 列配置 in card view and provides single-item delete on cards and in the inspector', async () => {
    const remove = recorder(undefined);
    renderLibrary({
      at: '/library?view=card',
      seed: { ...ONLINE, demos: demoPage([makeDemo(0), makeDemo(1)]), detail: makeDemo(0) },
      client: { deleteDemo: remove.call, listDemos: () => Promise.resolve(demoPage([makeDemo(1)])) },
    });

    const columnsBtn = screen.getByRole<HTMLButtonElement>('button', { name: '列配置' });
    expect(columnsBtn.disabled).toBe(true);
    expect(document.body.textContent).toContain('仅表格视图支持列配置');

    // Card-level overflow menu exposes destructive single-item delete.
    fireEvent.pointerDown(
      screen.getByRole('button', { name: `更多操作：${makeDemo(1).display_name}` }),
      { button: 0, ctrlKey: false },
    );
    const menu = await screen.findByRole('menu');
    const delItem = within(menu).getByRole('menuitem', { name: '删除记录' });
    expect(delItem.getAttribute('data-tone')).toBe('destructive');
    fireEvent.click(delItem);

    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('删除 1 条记录？')).toBeTruthy();
    expect(within(dialog).getByText(makeDemo(1).display_name)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole('button', { name: '删除' }));
    await waitFor(() => expect(remove.calls()).toBe(1));
    expect(remove.lastArgs()[0]).toBe('demo-1');
  });

  it('creates and removes tags directly from the inspector', async () => {
    const createReviewTag = vi.fn().mockResolvedValue({
      id: 'tag-new',
      name: '残局',
      color: 'var(--color-accent)',
      created_at: '2026-08-01T00:00:00',
      updated_at: '2026-08-01T00:00:00',
    });
    const updateDemoMetadataBatch = vi.fn().mockResolvedValue([]);
    renderLibrary({
      seed: { ...ONLINE, detail: DEMO_FIXTURE, metadata: METADATA_FIXTURE },
      client: { createReviewTag, updateDemoMetadataBatch },
    });

    // Remove existing tag from inspector.
    fireEvent.click(screen.getByRole('button', { name: `移除标签 ${TAG_FIXTURE.name}` }));
    await waitFor(() => expect(updateDemoMetadataBatch).toHaveBeenCalledTimes(1));
    expect(updateDemoMetadataBatch.mock.calls[0]?.[0]).toMatchObject({
      demo_ids: [DEMO_FIXTURE.id],
      remove_tag_ids: [TAG_FIXTURE.id],
    });

    // Create and apply a brand-new tag inline from inspector.
    fireEvent.click(screen.getByRole('button', { name: '新建标签' }));
    const input = screen.getByRole('textbox', { name: '新标签名称' });
    fireEvent.change(input, { target: { value: '残局' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    await waitFor(() => expect(createReviewTag).toHaveBeenCalledWith({ name: '残局', color: 'var(--color-accent)' }));
    await waitFor(() => expect(updateDemoMetadataBatch).toHaveBeenCalledTimes(2));
    expect(updateDemoMetadataBatch.mock.calls[1]?.[0]).toMatchObject({
      demo_ids: [DEMO_FIXTURE.id],
      add_tag_ids: ['tag-new'],
    });
  });
});
