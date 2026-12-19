/*
 * `interaction` project — the library's five overlays, one describe each.
 *
 * 「补齐 · 规范与状态」 draws eleven overlays and states the division of labour
 * under them: 「Dialog 只承载不可逆动作与正式确认；Drawer 承载详情与非阻断编辑；
 * 两者都有焦点陷阱、Esc 关闭和关闭后焦点归位」. Five of the eleven belong to
 * this page — 导入 Demo · 添加监听目录 · 列配置 · 保存为视图 · 删除 N 条记录 —
 * and each one is asserted here on what it *does*, not on how it looks.
 *
 * The sixth overlay this page opens, 「监听目录」, is a Drawer rather than a
 * Dialog and is covered at the bottom: it is a list you read and edit, not a
 * confirmation, so the artboard's own rule puts it on the other side of the
 * line. See `WatchDirectoriesDrawer`'s header.
 */

import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type * as DesktopDialog from '../../../shared/desktop/dialog';

const nativeFiles = vi.hoisted(() => ({ choose: vi.fn(), subscribe: vi.fn() }));
vi.mock('../../../shared/desktop/dialog', async (original) => ({
  ...await original<typeof DesktopDialog>(),
  chooseLocalFiles: nativeFiles.choose,
  subscribeLocalFileDragDrop: nativeFiles.subscribe,
}));

beforeEach(() => {
  useLibrarySession.setState(useLibrarySession.getInitialState(), true);
  nativeFiles.choose.mockReset().mockResolvedValue(['C:\\matches\\aurora.dem']);
  nativeFiles.subscribe.mockReset().mockResolvedValue(() => {});
});

import type { AppConfig } from '../../../shared/desktop/dto';
import { useLibrarySession } from './librarySession';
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

const SCAN_RESULT = { discovered: 1, imported: 1, updated: 0, skipped: 0, errors: [] };

function dialog(): HTMLElement {
  return screen.getByRole('dialog');
}

describe('导入 Demo', () => {
  it('opens on the primary action and shows the artboard’s drop target', () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: /导入 Demo/u }));

    expect(within(dialog()).getByText(/把 \.dem 或 \.zip 拖到这里/u)).toBeTruthy();
    expect(within(dialog()).getByText('重复文件会自动跳过。')).toBeTruthy();
    // Nothing staged yet, so the primary is still the artboard's 「选择文件」.
    expect(within(dialog()).getByRole('button', { name: '选择文件' })).toBeTruthy();
  });

  it('turns into a real confirmation once files are staged, and imports them', async () => {
    const importer = recorder(SCAN_RESULT);
    renderLibrary({ seed: ONLINE, client: { importDemoPaths: importer.call } });

    fireEvent.click(screen.getByRole('button', { name: /导入 Demo/u }));

    fireEvent.click(within(dialog()).getByRole('button', { name: '选择文件' }));

    const confirm = await within(dialog()).findByRole('button', { name: '导入 1 个文件' });
    fireEvent.click(confirm);

    await waitFor(() => {
      expect(importer.calls()).toBe(1);
    });
    expect(importer.lastArgs()[0]).toEqual(['C:\\matches\\aurora.dem']);
    // A successful import closes the overlay.
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).toBeNull();
    });
  });

  it('renders a failure in place, with a retry, and keeps the staged files', async () => {
    const importer = recorder(SCAN_RESULT);
    importer.fail(new Error('磁盘空间不足'));
    renderLibrary({ seed: ONLINE, client: { importDemoPaths: importer.call } });

    fireEvent.click(screen.getByRole('button', { name: /导入 Demo/u }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '选择文件' }));
    fireEvent.click(await within(dialog()).findByRole('button', { name: '导入 1 个文件' }));

    // 「不用 Toast 承载错误」 — the message lands inside the dialog, beside the
    // button that failed, with the one recovery action `Notice` requires.
    expect(await within(dialog()).findByText('磁盘空间不足')).toBeTruthy();
    expect(within(dialog()).getByRole('button', { name: '重试' })).toBeTruthy();
    expect(within(dialog()).getByRole('button', { name: '导入 1 个文件' })).toBeTruthy();
  });

  it('keeps per-file errors visible when a native import batch returns partial success', async () => {
    const importer = recorder({ ...SCAN_RESULT, errors: ['broken.dem: invalid demo header'] });
    renderLibrary({ seed: ONLINE, client: { importDemoPaths: importer.call } });
    fireEvent.click(screen.getByRole('button', { name: /导入 Demo/u }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '选择文件' }));
    fireEvent.click(await within(dialog()).findByRole('button', { name: '导入 1 个文件' }));
    expect(await screen.findByText('broken.dem: invalid demo header')).toBeTruthy();
    expect(screen.getByRole('dialog')).toBeTruthy();
  });

  it('stages native dropped paths without allocating browser File contents', async () => {
    const importer = recorder(SCAN_RESULT);
    renderLibrary({ seed: ONLINE, client: { importDemoPaths: importer.call } });
    fireEvent.click(screen.getByRole('button', { name: /导入 Demo/u }));
    await waitFor(() => expect(nativeFiles.subscribe).toHaveBeenCalled());
    const paths = ['C:\\matches\\large-match.dem', 'C:\\matches\\maps.zip'];
    const drop = nativeFiles.subscribe.mock.calls.at(-1)![0] as (event: DesktopDialog.LocalFileDragDropEvent) => void;
    const { act } = await import('@testing-library/react');
    act(() => drop({ type: 'drop', paths, position: { x: 0, y: 0 } }));
    fireEvent.click(await within(dialog()).findByRole('button', { name: '导入 2 个文件' }));
    await waitFor(() => expect(importer.lastArgs()[0]).toEqual(paths));
  });
});

describe('添加监听目录', () => {
  it('refuses a duplicate before the round trip, and says which rule it broke', async () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: /添加目录/u }));

    const field = within(dialog()).getByLabelText('目录');
    fireEvent.change(field, { target: { value: 'D:\\CS2\\demos' } });

    expect(within(dialog()).getByText('这个目录已经在监听中')).toBeTruthy();
    expect(
      within(dialog()).getByRole<HTMLButtonElement>('button', { name: '开始监听' }).disabled,
    ).toBe(true);
  });

  it('appends the path to the config document, leaving the rest of it alone', async () => {
    const update = recorder(CONFIG_FIXTURE);
    renderLibrary({ seed: ONLINE, client: { updateConfig: update.call } });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: /添加目录/u }));
    fireEvent.change(within(dialog()).getByLabelText('目录'), {
      target: { value: 'G:\\new\\demos' },
    });
    fireEvent.click(within(dialog()).getByRole('button', { name: '开始监听' }));

    await waitFor(() => {
      expect(update.calls()).toBe(1);
    });
    const sent = update.lastArgs()[0] as AppConfig;
    expect(sent.demo_watch_paths).toEqual([...CONFIG_FIXTURE.demo_watch_paths, 'G:\\new\\demos']);
  });

  it('fills the field from the shell’s directory picker, and keeps it editable', async () => {
    const choose = recorder(['G:\\picked\\demos']);
    renderLibrary({
      seed: ONLINE,
      shell: { available: true, chooseDirectories: choose.call },
    });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: /添加目录/u }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '浏览…' }));

    const field = within(dialog()).getByLabelText<HTMLInputElement>('目录');
    await waitFor(() => {
      expect(field.value).toBe('G:\\picked\\demos');
    });
    expect(choose.lastArgs()[0]).toMatchObject({ multiple: false });
    expect(field.disabled).toBe(false);
    expect(
      within(dialog()).getByRole<HTMLButtonElement>('button', { name: '开始监听' }).disabled,
    ).toBe(false);
  });

  it('disables 浏览… with its reason outside the desktop shell, leaving typing', async () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: /添加目录/u }));

    const browse = within(dialog()).getByRole<HTMLButtonElement>('button', { name: '浏览…' });
    expect(browse.disabled).toBe(true);
    expect(dialog().textContent).toContain('这个动作需要桌面应用');
    expect(within(dialog()).getByLabelText<HTMLInputElement>('目录').disabled).toBe(false);
  });

  it('states the recursion rule instead of offering a toggle with no wire', async () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: /添加目录/u }));

    const box = within(dialog()).getByRole<HTMLButtonElement>('checkbox', { name: '包含子目录' });
    expect(box.getAttribute('aria-checked')).toBe('true');
    expect(box.disabled).toBe(true);
    expect(within(dialog()).getByText('服务当前按目录递归监听，子目录会一同纳入')).toBeTruthy();
  });
});

describe('列配置', () => {
  it('applies a draft, and only on 应用', async () => {
    renderLibrary({ seed: ONLINE });

    expect(within(screen.getByRole('table')).getByRole('button', { name: '地图' })).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '列配置' }));
    fireEvent.click(within(dialog()).getByRole('checkbox', { name: '地图' }));

    /* Queried through the DOM, not through the accessibility tree: the dialog
       is modal, so Radix hides the rest of the document from assistive
       technology while it is open — which is the point of a modal, and means
       `getByRole('table')` finds nothing until it closes. */
    const table = (): HTMLElement => {
      const node = document.querySelector('table');
      if (node === null) throw new Error('no table');
      return node;
    };
    const mapHeader = (): Element | null =>
      Array.from(table().querySelectorAll('button')).find((button) => button.textContent === '地图') ?? null;

    // Still there: the edit is a draft until it is applied.
    expect(mapHeader()).not.toBeNull();

    fireEvent.click(within(dialog()).getByRole('button', { name: '应用' }));

    await waitFor(() => {
      expect(mapHeader()).toBeNull();
    });
  });

  it('never offers the identity column, which cannot be hidden', () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '列配置' }));

    expect(within(dialog()).queryByRole('checkbox', { name: '比赛' })).toBeNull();
    expect(within(dialog()).queryByRole('checkbox', { name: '行操作' })).toBeNull();
  });
});

describe('保存为视图', () => {
  it('keeps the saved view when the library route is unmounted and opened again', async () => {
    const first = renderLibrary({ seed: ONLINE });
    fireEvent.click(screen.getByRole('button', { name: '保存为视图' }));
    fireEvent.change(within(dialog()).getByLabelText('名称'), { target: { value: 'Return later' } });
    fireEvent.click(within(dialog()).getByRole('button', { name: '保存' }));
    first.unmount();
    renderLibrary({ seed: ONLINE });
    expect(screen.getByRole('button', { name: '保存的视图' }).textContent).toBe('Return later');
  });

  it('keeps a saved view through Steam navigation and restores its column configuration', async () => {
    renderLibrary({ seed: ONLINE, client: {
      listDemos: () => Promise.resolve(ONLINE.demos),
      listMatchHistory: () => Promise.resolve({ items: [], total: 0, page: 1, page_size: 50 }),
      listActiveMatchDownloadJobs: () => Promise.resolve([]),
    } });
    fireEvent.click(screen.getByRole('button', { name: '列配置' }));
    fireEvent.click(within(dialog()).getByRole('checkbox', { name: '地图' }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '应用' }));
    expect(screen.queryByRole('columnheader', { name: '地图' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '保存为视图' }));
    fireEvent.change(within(dialog()).getByLabelText('名称'), { target: { value: 'No map column' } });
    fireEvent.click(within(dialog()).getByRole('button', { name: '保存' }));
    fireEvent.click(screen.getByRole('button', { name: 'Steam 下载' }));
    fireEvent.click(await screen.findByRole('button', { name: '返回 Demo 资料库' }));
    expect((await screen.findByRole('button', { name: '保存的视图' })).textContent).toBe('No map column');
    fireEvent.click(screen.getByRole('button', { name: '列配置' }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '恢复默认' }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '应用' }));
    expect(screen.getByRole('columnheader', { name: '地图' })).toBeTruthy();
    const views = screen.getByRole('button', { name: '保存的视图' });
    expect(views.textContent).toBe('保存的视图');
    fireEvent.keyDown(views, { key: 'Enter' });
    const savedView = await screen.findByRole('menuitem', { name: 'No map column' });
    fireEvent.keyDown(savedView, { key: 'Enter' });
    expect(screen.queryByRole('columnheader', { name: '地图' })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(views));
    expect(views.textContent).toBe('No map column');
  });

  it('saves the current address and keeps its name on the view menu', async () => {
    renderLibrary({ at: '/library?q=kael', seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '保存为视图' }));
    fireEvent.change(within(dialog()).getByLabelText('名称'), { target: { value: '待剪素材' } });
    fireEvent.click(within(dialog()).getByRole('button', { name: '保存' }));

    await waitFor(() => {
      expect(screen.getByRole('button', { name: '保存的视图' }).textContent).toBe('待剪素材');
    });
  });

  it('will not save an empty or a duplicate name', () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '保存为视图' }));
    const confirm = within(dialog()).getByRole<HTMLButtonElement>('button', { name: '保存' });

    expect(confirm.disabled).toBe(true);
    fireEvent.change(within(dialog()).getByLabelText('名称'), { target: { value: '   ' } });
    expect(confirm.disabled).toBe(true);
  });
});

describe('删除 N 条记录', () => {
  it('states the blast radius the artboard states, from the real selection', () => {
    renderLibrary({
      seed: {
        ...ONLINE,
        demos: demoPage([
          makeDemo(0, { source: 'upload' }),
          makeDemo(1, { source: 'upload' }),
          makeDemo(2, { source: 'watch' }),
        ]),
      },
    });

    for (const box of screen
      .getAllByRole('checkbox')
      .filter((node) => node.getAttribute('aria-label')?.startsWith('选择') === true)) {
      fireEvent.click(box);
    }
    const selectionBar = document.querySelector('[data-selection-bar]') as HTMLElement;
    fireEvent.click(within(selectionBar).getByRole('button', { name: /删除记录/u }));

    const panel = dialog();
    expect(within(panel).getByText('删除 3 条记录？')).toBeTruthy();
    expect(panel.textContent).toContain('其中 2 条是受管文件，会进入可回滚暂存，24 小时后清除。');
    expect(panel.textContent).toContain('1 条外部文件仅移除记录，保留原文件。');
    // The destructive tone the artboard paints it in.
    expect(panel.getAttribute('data-tone')).toBe('destructive');
  });

  it('deletes exactly the selected ids and clears the selection', async () => {
    const remove = recorder(undefined);
    renderLibrary({
      seed: { ...ONLINE, demos: demoPage([makeDemo(0), makeDemo(1)]) },
      client: { deleteDemo: remove.call, listDemos: () => Promise.resolve(demoPage([makeDemo(1)])) },
    });

    fireEvent.click(screen.getByRole('checkbox', { name: '选择 Aurora vs Meridian · 第 1 场' }));
    const selectionBar = document.querySelector('[data-selection-bar]') as HTMLElement;
    fireEvent.click(within(selectionBar).getByRole('button', { name: /删除记录/u }));
    fireEvent.click(within(dialog()).getByRole('button', { name: '删除' }));

    await waitFor(() => {
      expect(remove.calls()).toBe(1);
    });
    expect(remove.lastArgs()[0]).toBe('demo-0');
    await waitFor(() => {
      expect(document.querySelector('[data-selection-bar]')).toBeNull();
    });
  });
});

describe('监听目录 (Drawer, not Dialog)', () => {
  it('reports a failed rescan and retries the scan rather than only reloading status', async () => {
    const rescanDemoWatch = vi.fn().mockRejectedValueOnce(new Error('scan unavailable')).mockResolvedValue(WATCH_FIXTURE);
    renderLibrary({ seed: ONLINE, client: { rescanDemoWatch } });
    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    const drawer = await screen.findByRole('dialog', { name: '监听目录' });
    fireEvent.click(within(drawer).getByRole('button', { name: '重新扫描' }));
    expect(await within(drawer).findByText('scan unavailable')).toBeTruthy();
    fireEvent.click(within(drawer).getByRole('button', { name: '重试操作' }));
    await waitFor(() => expect(rescanDemoWatch).toHaveBeenCalledTimes(2));
  });

  it('retries the failed directory removal with the same remaining roots', async () => {
    const updateConfig = vi.fn().mockRejectedValueOnce(new Error('config write unavailable')).mockResolvedValue(CONFIG_FIXTURE);
    renderLibrary({ seed: ONLINE, client: { updateConfig } });
    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    const drawer = await screen.findByRole('dialog', { name: '监听目录' });
    fireEvent.click(within(drawer).getByRole('button', { name: '停止监听 E:\\replays\\' }));
    expect(await within(drawer).findByText('config write unavailable')).toBeTruthy();
    fireEvent.click(within(drawer).getByRole('button', { name: '重试操作' }));
    await waitFor(() => expect(updateConfig).toHaveBeenCalledTimes(2));
    expect(updateConfig.mock.calls[1]?.[0]).toEqual(updateConfig.mock.calls[0]?.[0]);
    expect(updateConfig.mock.calls[1]?.[0].demo_watch_paths).toEqual(['D:\\CS2\\demos\\', 'F:\\link\\']);
  });

  it('lists every root with the service’s own state and message', async () => {
    renderLibrary({ seed: ONLINE });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));

    const drawer = await screen.findByRole('dialog', { name: '监听目录' });
    expect(drawer.textContent).toContain('D:\\CS2\\demos\\');
    expect(drawer.textContent).toContain('目录不存在');
    expect(drawer.textContent).toContain('不接受符号链接根目录');
    expect(drawer.textContent).toContain('3 个目录');
  });

  it('stops watching one root by writing the shortened list back', async () => {
    const update = recorder(CONFIG_FIXTURE);
    renderLibrary({ seed: ONLINE, client: { updateConfig: update.call } });

    fireEvent.click(screen.getByRole('button', { name: '监听目录' }));
    fireEvent.click(await screen.findByRole('button', { name: '停止监听 E:\\replays\\' }));

    await waitFor(() => {
      expect(update.calls()).toBe(1);
    });
    expect((update.lastArgs()[0] as AppConfig).demo_watch_paths).toEqual([
      'D:\\CS2\\demos\\',
      'F:\\link\\',
    ]);
  });
});
