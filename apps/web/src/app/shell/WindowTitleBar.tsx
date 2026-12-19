/*
 * App shell — the self-drawn Windows tall title bar (`--h-titlebar`, 48px).
 *
 * The shell draws it as three columns across one 48px bar:
 *
 *   ┌ 1fr ──────────────────────┬ 380px ─────────────────┬ 1fr ─────────────┐
 *   │ V  VIBE CS │ crumb        │ ⌕ 跳转、搜索…  CTRL K │      🔔 │ ─ ▢ ✕ │
 *   └────────────┴──────────────┴────────────────────────┴─────────┴───────┘
 *
 * The brand block is exactly `--w-nav` wide and carries the same right-hand
 * hairline as the rail below it, so brand and rail share one vertical edge;
 * when the rail collapses the block follows it to `--w-nav-collapsed`.
 * Window controls sit on the right — this is a Windows-first desktop app and
 * Frame draws them there.
 *
 * The search field sits on the window's own centre line, not in whatever is
 * left between the crumb and the bell: the outer columns are equal `1fr`
 * tracks, so the field stays put across routes and rail states instead of
 * drifting with the crumb's length. Each outer track is at least its content
 * (`minmax(max-content, 1fr)`), so a long crumb in a narrow window pushes the
 * field aside rather than overlapping it, and the field itself is
 * `minmax(0, …)` so it is what shrinks first.
 *
 * Two folds against the reference, both required by §3:
 *   · the Ctrl K field is drawn 400px wide; §3.5 folds 400 into `--w-inspector`
 *     (380).
 *   · the same field is drawn 28px tall; §3.3 sets a 32px floor with no
 *     exceptions, so it is `--h-ctl-sm`.
 *
 * Window control behaviour is ported from the pre-redesign
 * `app/WindowTitleBar.tsx` unchanged — dragging, double-click-to-maximise and
 * the "ignore the press when it landed on a control" rule were already right.
 * The Tauri window is reached through an adapter so a test can pass its own:
 * when `adapter` is given the component never touches `@tauri-apps/api`.
 */

import { CopyRegular } from '@fluentui/react-icons/svg/copy';
import { DismissRegular } from '@fluentui/react-icons/svg/dismiss';
import { SquareRegular } from '@fluentui/react-icons/svg/square';
import { SubtractRegular } from '@fluentui/react-icons/svg/subtract';
import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { Bell, Search, Sparkles } from 'lucide-react';
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react';

import { cn } from '../../design/layout';
import { Button, Kbd } from '../../design/primitives';
import { isDesktopShell } from '../../shared/desktop/dialog';
import { useShellStore } from './shellStore';
import type { WorkspaceMode } from './navigation';
import { WorkspaceModeMenu } from './WorkspaceModeMenu';

export interface DesktopWindowAdapter {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  startDragging(): Promise<void>;
  isMaximized(): Promise<boolean>;
  onResized(handler: () => void): Promise<() => void>;
}

interface PointerDownDetails {
  button: number;
  doubleClick: boolean;
}

export interface WindowTitleBarController {
  minimize(): Promise<void>;
  toggleMaximize(): Promise<void>;
  close(): Promise<void>;
  startDragging(): Promise<void>;
  handlePointerDown(details: PointerDownDetails): Promise<void>;
}

/**
 * Wraps an adapter so that a missing window (the browser dev server) is a
 * no-op and a rejected call is reported rather than thrown into the void.
 */
export function createWindowTitleBarController(
  adapter: DesktopWindowAdapter | null,
  reportError: (cause: unknown) => void,
  onSuccess?: () => void,
): WindowTitleBarController {
  const run = async (operation: (window: DesktopWindowAdapter) => Promise<void>) => {
    if (!adapter) return;
    try {
      await operation(adapter);
      onSuccess?.();
    } catch (cause) {
      reportError(cause);
    }
  };

  const toggleMaximize = () => run((window) => window.toggleMaximize());

  return {
    minimize: () => run((window) => window.minimize()),
    toggleMaximize,
    close: () => run((window) => window.close()),
    startDragging: () => run((window) => window.startDragging()),
    handlePointerDown: async ({ button, doubleClick }) => {
      if (button !== 0) return;
      if (doubleClick) {
        await toggleMaximize();
        return;
      }
      await run((window) => window.startDragging());
    },
  };
}

async function resolveDesktopWindow(): Promise<DesktopWindowAdapter | null> {
  if (!isDesktopShell()) return null;
  const { getCurrentWindow } = await import('@tauri-apps/api/window');
  return getCurrentWindow();
}

export interface WindowTitleBarProps {
  /** Current work lens shown in the former brand block. */
  mode?: WorkspaceMode | undefined;
  /** Switches the shell navigation and lands on that lens's remembered entry. */
  onModeChange?: ((mode: WorkspaceMode) => void) | undefined;
  /** 「资料库 › Aurora vs Meridian › 概览」. Owned by the route. */
  crumb?: ReactNode;
  /** Opens the command palette. The Ctrl K key binding belongs to the palette. */
  onOpenCommandPalette?: (() => void) | undefined;
  /** Opens the shell-level background activity drawer. */
  onOpenActivity?: (() => void) | undefined;
  /** Opens or toggles the app-wide Agent Co-Pilot drawer. */
  onOpenAgent?: (() => void) | undefined;
  agentOpen?: boolean | undefined;
  activityUnreadCount?: number | undefined;
  activityActiveCount?: number | undefined;
  activityFailedCount?: number | undefined;
  /** Overrides the persisted rail state; the brand block tracks the rail width. */
  navCollapsed?: boolean | undefined;
  /**
   * The desktop window. `undefined` resolves the real one lazily, `null` means
   * "no window" (browser), an object is used as given — which is how tests
   * keep Tauri out of the tree.
   */
  adapter?: DesktopWindowAdapter | null | undefined;
  className?: string | undefined;
  /**
   * Focused routes replace the mode menu, breadcrumb and search with their own
   * single studio row. The callback receives the slot element they portal into.
   */
  studioSlot?: ((element: HTMLDivElement | null) => void) | undefined;
}

/* Windows caption controls use a system-width backplate rather than the
   product spacing scale. 46px is the logical caption width; the title bar
   height remains responsive to the standard/tall Windows title-bar mode. */
const CONTROL_CLASS =
  'pointer-events-auto h-full w-[46px] flex-none rounded-none border-0 text-neutral-700 ' +
  'focus-visible:-outline-offset-2 hover:not-disabled:bg-neutral-200 hover:not-disabled:text-text active:not-disabled:bg-neutral-300';

/** A press that started on a control is that control's, not the drag region's. */
const NO_DRAG_SELECTOR = 'button, a, input, textarea, select, [data-window-no-drag]';

/** React also bubbles events from layers portalled out of the bar (the mode
 * menu) to it; a drag started there would swallow the release they act on. */
function startsOnDragRegion({ target, currentTarget }: ReactPointerEvent<HTMLElement>): boolean {
  return target instanceof Element && currentTarget.contains(target) && target.closest(NO_DRAG_SELECTOR) === null;
}

export function WindowTitleBar({
  mode,
  onModeChange,
  crumb,
  onOpenCommandPalette,
  onOpenActivity,
  onOpenAgent,
  agentOpen = false,
  activityUnreadCount = 0,
  activityActiveCount = 0,
  activityFailedCount = 0,
  navCollapsed,
  adapter,
  className,
  studioSlot,
}: WindowTitleBarProps) {
  const storedMode = useShellStore((state) => state.mode);
  const storedNavCollapsed = useShellStore((state) => state.navCollapsed);
  const currentMode = mode ?? storedMode;
  const collapsed = navCollapsed ?? storedNavCollapsed;

  const [desktopWindow, setDesktopWindow] = useState<DesktopWindowAdapter | null>(adapter ?? null);
  const [actionFailed, setActionFailed] = useState(false);
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (adapter !== undefined) {
      // oxlint-disable-next-line react/set-state-in-effect -- adopts the injected adapter; the resolved one arrives asynchronously below
      setDesktopWindow(adapter);
      return undefined;
    }
    let active = true;
    void resolveDesktopWindow()
      .then((window) => {
        if (active) {
          setDesktopWindow(window);
          setActionFailed(false);
        }
      })
      .catch(() => {
        if (active) setActionFailed(true);
      });
    return () => {
      active = false;
    };
  }, [adapter]);

  const controller = useMemo(
    () =>
      createWindowTitleBarController(
        desktopWindow,
        () => setActionFailed(true),
        () => setActionFailed(false),
      ),
    [desktopWindow],
  );
  const controlClass = CONTROL_CLASS;
  const syncMaximizedState = useCallback(async () => {
    if (desktopWindow === null) return;
    try {
      setMaximized(await desktopWindow.isMaximized());
      setActionFailed(false);
    } catch {
      setActionFailed(true);
    }
  }, [desktopWindow]);

  useEffect(() => {
    if (desktopWindow === null) {
      // oxlint-disable-next-line react/set-state-in-effect -- no window means not maximized; the real state arrives from the listener below
      setMaximized(false);
      return undefined;
    }
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void syncMaximizedState();
    void desktopWindow.onResized(() => void syncMaximizedState())
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => setActionFailed(true));
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [desktopWindow, syncMaximizedState]);

  const toggleWindowMaximize = async () => {
    await controller.toggleMaximize();
    await syncMaximizedState();
  };

  const onPointerDown = (event: ReactPointerEvent<HTMLElement>) => {
    if (!startsOnDragRegion(event)) return;
    void controller.handlePointerDown({ button: event.button, doubleClick: false });
  };

  const onDoubleClick = (event: ReactPointerEvent<HTMLElement>) => {
    if (!startsOnDragRegion(event)) return;
    event.preventDefault();
    void toggleWindowMaximize();
  };

  return (
    <header
      data-shell-titlebar={collapsed ? 'nav-collapsed' : 'nav-expanded'}
      onPointerDown={onPointerDown}
      onDoubleClick={onDoubleClick}
      className={cn(
        studioSlot === undefined
          ? 'grid flex-none grid-cols-[minmax(0,1fr)_minmax(0,var(--w-inspector))_minmax(max-content,1fr)] items-stretch'
          : 'flex flex-none items-stretch',
        'border-b border-divider bg-surface-chrome',
        'h-[var(--h-titlebar)]',
        className,
      )}
    >
      {studioSlot === undefined ? (
        <>
      <div className="flex min-w-0 items-stretch">
        <div
          data-titlebar-mode={currentMode}
          className={cn(
            'flex flex-none items-stretch border-r border-divider',
            collapsed ? 'w-[var(--w-nav-collapsed)]' : 'w-[var(--w-nav)]',
          )}
        >
          <WorkspaceModeMenu
            mode={currentMode}
            collapsed={collapsed}
            onModeChange={onModeChange}
          />
        </div>
        {/* A `div`, not a `span`: the crumb is a `<nav>` with a list in it. */}
        <div className="flex min-w-0 flex-1 items-center overflow-hidden px-3 md:px-4">
          <div className="min-w-0 flex-1 truncate">{crumb}</div>
        </div>
      </div>

      <Button
        variant="secondary"
        size="sm"
        data-window-no-drag
        data-titlebar-command
        onClick={onOpenCommandPalette}
        className={
          'w-full min-w-0 justify-start self-center ' +
          'border-divider bg-bg font-body font-normal text-neutral-600 ' +
          'hover:not-disabled:border-neutral-400 hover:not-disabled:bg-neutral-100 hover:not-disabled:text-text active:not-disabled:bg-neutral-200'
        }
      >
        <Search size={14} strokeWidth={1.5} aria-hidden="true" className="flex-none" />
        <span className="min-w-0 flex-1 truncate text-left">
          <Trans>跳转、搜索比赛或作品</Trans>
        </span>
        <Kbd className="hidden tracking-wide md:inline-flex">CTRL K</Kbd>
      </Button>
        </>
      ) : (
        <>
          <div ref={studioSlot} data-studio-titlebar-slot className="flex min-w-0 flex-1 items-stretch" />
          {/* The studio keeps global commands and mode switching as compact right controls. */}
          <div className="flex flex-none items-center pr-1">
            <Button
              variant="ghost"
              size="sm"
              icon
              data-window-no-drag
              data-titlebar-command
              aria-label={t`跳转、搜索比赛或作品`}
              title={t`跳转、搜索比赛或作品 (Ctrl+Shift+P)`}
              onClick={onOpenCommandPalette}
              className="text-neutral-600 hover:not-disabled:text-text"
            >
              <Search size={15} strokeWidth={1.5} aria-hidden="true" />
            </Button>
          </div>
          <div data-titlebar-mode={currentMode} className="flex w-[var(--w-nav-collapsed)] flex-none items-stretch border-x border-divider">
            <WorkspaceModeMenu mode={currentMode} collapsed showBrand={false} onModeChange={onModeChange} />
          </div>
        </>
      )}

      <div className="flex min-w-0 items-stretch justify-end">
        {studioSlot !== undefined || onOpenAgent === undefined ? null : (
          <Button
            variant={agentOpen ? 'primary' : 'secondary'}
            size="sm"
            data-window-no-drag
            data-titlebar-agent
            aria-pressed={agentOpen}
            title={t`Agent 助手 (Ctrl+Shift+A)`}
            onClick={onOpenAgent}
            className={cn(
              'ml-2 self-center gap-1.5',
              !agentOpen && 'border-divider text-neutral-700 hover:not-disabled:border-neutral-400 hover:not-disabled:text-text',
            )}
          >
            <Sparkles size={14} strokeWidth={1.6} aria-hidden="true" />
            <span className="hidden sm:inline"><Trans>Agent</Trans></span>
          </Button>
        )}
        {onOpenActivity === undefined ? null : (() => {
          const attentionCount = activityActiveCount + activityFailedCount;
          const badgeCount = activityUnreadCount > 0 ? activityUnreadCount : attentionCount;
          const badgeTone = activityFailedCount > 0 && activityUnreadCount === 0
            ? 'border-fail bg-fail text-on-accent'
            : 'border-accent bg-accent text-on-accent';
          const activityLabel = activityUnreadCount > 0
            ? t`后台任务，${activityUnreadCount} 条未读`
            : activityActiveCount > 0 && activityFailedCount > 0
              ? t`后台任务，${activityActiveCount} 条进行中，${activityFailedCount} 条失败`
              : activityFailedCount > 0
                ? t`后台任务，${activityFailedCount} 条失败`
                : activityActiveCount > 0
                  ? t`后台任务，${activityActiveCount} 条进行中`
                  : t`后台任务`;

          return (
            <Button
              variant="secondary"
              size="sm"
              icon
              data-window-no-drag
              data-titlebar-activity
              aria-label={activityLabel}
              onClick={onOpenActivity}
              className="relative mx-2 self-center border-divider text-neutral-700 hover:not-disabled:border-neutral-400 hover:not-disabled:text-text md:mx-4"
            >
              <Bell size={15} strokeWidth={1.5} aria-hidden="true" />
              {badgeCount > 0 ? (
                <span
                  aria-hidden="true"
                  {...(activityUnreadCount > 0 ? { 'data-activity-unread': activityUnreadCount } : {})}
                  {...(activityActiveCount > 0 ? { 'data-activity-active': activityActiveCount } : {})}
                  {...(activityFailedCount > 0 ? { 'data-activity-failed': activityFailedCount } : {})}
                  className={cn(
                    'absolute -right-1.5 -top-1.5 flex h-4 min-w-4 items-center justify-center rounded-full border px-1 font-mono text-xs leading-none tabular-nums',
                    badgeTone,
                  )}
                >
                  {badgeCount > 99 ? '99+' : badgeCount}
                </span>
              ) : null}
            </Button>
          );
        })()}

        <div data-window-no-drag className="flex flex-none items-stretch">
          {actionFailed ? (
            <span
              role="status"
              data-window-action-failed
              className="self-center whitespace-nowrap px-2.5 text-xs text-fail-text"
            >
              <Trans>窗口操作失败</Trans>
            </span>
          ) : null}
          <Button
            variant="ghost"
            size="sm"
            icon
            data-window-control="minimize"
            aria-label={t`最小化窗口`}
            title={t`最小化窗口`}
            onClick={() => void controller.minimize()}
            className={controlClass}
          >
            <SubtractRegular className="size-4" aria-hidden="true" />
          </Button>
          <Button
            variant="ghost"
            size="sm"
            icon
            data-window-control="maximize"
            data-window-state={maximized ? 'restore' : 'maximize'}
            aria-label={maximized ? t`还原窗口` : t`最大化窗口`}
            title={maximized ? t`还原窗口` : t`最大化窗口`}
            onClick={() => void toggleWindowMaximize()}
            className={controlClass}
          >
            {maximized
              ? <CopyRegular className="size-3.5" aria-hidden="true" />
              : <SquareRegular className="size-3.5" aria-hidden="true" />}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            icon
            data-window-control="close"
            aria-label={t`关闭窗口`}
            title={t`关闭窗口`}
            onClick={() => void controller.close()}
            className={cn(controlClass, 'hover:not-disabled:bg-fail hover:not-disabled:text-on-accent')}
          >
            <DismissRegular className="size-4" aria-hidden="true" />
          </Button>
        </div>
      </div>
    </header>
  );
}
