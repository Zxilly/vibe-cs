import { beforeEach, describe, expect, it, vi } from 'vitest';

import { renderMarkup } from '../../test/render';
import { resetShellStore } from './shellStore';
import {
  createWindowTitleBarController,
  WindowTitleBar,
  type DesktopWindowAdapter,
} from './WindowTitleBar';

beforeEach(() => {
  resetShellStore();
});

/** The adapter's mocks as plain properties, so a test can assert on them directly. */
function stubWindow() {
  return {
    minimize: vi.fn(async () => undefined),
    toggleMaximize: vi.fn(async () => undefined),
    close: vi.fn(async () => undefined),
    startDragging: vi.fn(async () => undefined),
    isMaximized: vi.fn(async () => false),
    onResized: vi.fn(async () => () => undefined),
  } satisfies DesktopWindowAdapter;
}

function stubAdapter(overrides: Partial<DesktopWindowAdapter> = {}): DesktopWindowAdapter {
  return { ...stubWindow(), ...overrides };
}

describe('WindowTitleBar', () => {
  it('uses the Windows tall title-bar height, with the mode switch exactly as wide as the rail below it', () => {
    const html = renderMarkup(<WindowTitleBar adapter={null} />);

    expect(html).toContain('h-[var(--h-titlebar)]');
    expect(html).toContain('data-shell-titlebar="nav-expanded"');
    expect(html).toContain('w-[var(--w-nav)]');
    expect(html).toContain('bg-surface-chrome');
    expect(html).toContain('data-titlebar-mode="edit"');
    expect(html).toContain('剪辑模式');
    expect(html).not.toContain('VIBE CS');
  });

  it('follows the rail to 56px when the rail is collapsed', () => {
    const html = renderMarkup(<WindowTitleBar adapter={null} navCollapsed />);

    expect(html).toContain('data-shell-titlebar="nav-collapsed"');
    expect(html).toContain('w-[var(--w-nav-collapsed)]');
    // The wordmark is retired; the compact switch keeps only its mode icon.
    expect(html).not.toContain('VIBE CS');
  });

  it('can render analysis as the current work lens', () => {
    const html = renderMarkup(<WindowTitleBar adapter={null} mode="analysis" />);
    expect(html).toContain('data-titlebar-mode="analysis"');
    expect(html).toContain('分析模式');
  });

  it('carries the crumb and the Ctrl K entry of the frame', () => {
    const html = renderMarkup(
      <WindowTitleBar adapter={null} crumb="资料库 › Aurora vs Meridian › 概览" />,
    );

    expect(html).toContain('资料库 › Aurora vs Meridian › 概览');
    expect(html).toContain('跳转、搜索比赛或作品');
    expect(html).toContain('CTRL K');
    // §3.5 folds the artboard's 400px field into --w-inspector — the width of
    // the bar's centre column, which is what keeps the field on the window's
    // centre line across routes; §3.3 lifts its 28px height to the 32px floor.
    expect(html).toContain('grid-cols-[minmax(0,1fr)_minmax(0,var(--w-inspector))_minmax(max-content,1fr)]');
    expect(html).toContain('min-w-0 flex-1 truncate');
    expect(html).toContain('hidden tracking-wide md:inline-flex');
    expect(html).toContain('h-[var(--h-ctl-sm)]');
  });

  it('puts the three window controls on the right, each with a name', () => {
    const html = renderMarkup(<WindowTitleBar adapter={null} />);

    for (const control of ['minimize', 'maximize', 'close']) {
      expect(html).toContain(`data-window-control="${control}"`);
    }
    expect(html).toContain('aria-label="最小化窗口"');
    expect(html).toContain('aria-label="最大化窗口"');
    expect(html).toContain('aria-label="关闭窗口"');
    // The control cluster is excluded from the drag region.
    expect(html).toContain('data-window-no-drag');
    expect(html).toContain('w-[46px]');
    expect(html).not.toContain('w-9');
  });

  it('names the activity bell and renders its unread count', () => {
    const html = renderMarkup(
      <WindowTitleBar adapter={null} onOpenActivity={() => undefined} activityUnreadCount={3} />,
    );

    expect(html).toContain('data-titlebar-activity');
    expect(html).toContain('aria-label="后台任务，3 条未读"');
    expect(html).toContain('data-activity-unread="3"');
  });

  it('surfaces active and failed task counts on the activity bell when unread is zero', () => {
    const html = renderMarkup(
      <WindowTitleBar
        adapter={null}
        onOpenActivity={() => undefined}
        activityActiveCount={2}
        activityFailedCount={1}
      />,
    );

    expect(html).toContain('aria-label="后台任务，2 条进行中，1 条失败"');
    expect(html).toContain('data-activity-active="2"');
    expect(html).toContain('data-activity-failed="1"');
    expect(html).toContain('bg-fail');
    expect(html).toContain('>3</span>');
  });
});

/*
 * The controller is the part of the bar that has no markup, so it is asserted
 * here rather than in the jsdom pair: these cases are the pre-redesign
 * `app/WindowTitleBar.test.tsx` unit block, carried over when the component
 * moved into `app/shell/`.
 */
describe('WindowTitleBar controller', () => {
  it('is a no-op on every operation when there is no desktop window', async () => {
    const controller = createWindowTitleBarController(null, () => undefined);

    await expect(controller.minimize()).resolves.toBeUndefined();
    await expect(controller.toggleMaximize()).resolves.toBeUndefined();
    await expect(controller.close()).resolves.toBeUndefined();
    await expect(controller.startDragging()).resolves.toBeUndefined();
    await expect(
      controller.handlePointerDown({ button: 0, doubleClick: false }),
    ).resolves.toBeUndefined();
  });

  it('forwards minimize, maximize, close, and drag to the desktop window', async () => {
    const adapter = stubWindow();
    const controller = createWindowTitleBarController(adapter, () => undefined);

    await controller.minimize();
    await controller.toggleMaximize();
    await controller.close();
    await controller.startDragging();

    expect(adapter.minimize).toHaveBeenCalledOnce();
    expect(adapter.toggleMaximize).toHaveBeenCalledOnce();
    expect(adapter.close).toHaveBeenCalledOnce();
    expect(adapter.startDragging).toHaveBeenCalledOnce();
  });

  it('reports a rejected window call instead of swallowing it', async () => {
    const reportError = vi.fn();
    const cause = new Error('window gone');
    const controller = createWindowTitleBarController(
      stubAdapter({
        close: vi.fn(async () => {
          throw cause;
        }),
      }),
      reportError,
    );

    await expect(controller.close()).resolves.toBeUndefined();
    expect(reportError).toHaveBeenCalledWith(cause);
  });

  it('double-click toggles maximize without starting a drag', async () => {
    const adapter = stubWindow();
    const controller = createWindowTitleBarController(adapter, () => undefined);

    await controller.handlePointerDown({ button: 0, doubleClick: true });

    expect(adapter.toggleMaximize).toHaveBeenCalledOnce();
    expect(adapter.startDragging).not.toHaveBeenCalled();
  });

  it('ignores secondary-button pointer gestures', async () => {
    const adapter = stubWindow();
    const controller = createWindowTitleBarController(adapter, () => undefined);

    await controller.handlePointerDown({ button: 2, doubleClick: false });
    await controller.handlePointerDown({ button: 2, doubleClick: true });

    expect(adapter.startDragging).not.toHaveBeenCalled();
    expect(adapter.toggleMaximize).not.toHaveBeenCalled();
  });
});
