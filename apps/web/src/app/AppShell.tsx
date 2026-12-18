/** Shared window chrome, mode navigation, route boundaries and task drawer.
 * Project workspaces use the full viewport below the window title bar. */

import { msg, t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Outlet, useLocation, useNavigate } from 'react-router-dom';

import { useExportDiagnostics } from '../data/config';
import { useImportDemoPaths } from '../data/demos';
import { dataErrorMessage } from '../data/errors';
import { useHudIcons } from '../data/hudIcons';
import { useNativeShell, useRevealPath } from '../data/nativeShell';
import { useCreateProject } from '../data/projects';
import { useTaskFeed } from '../data/tasks';
import { stripVerbatimPaths } from '../shared/desktop/pathDisplay';
import { GameIconsProvider } from '../domain/hud/GameIcon';
import { ActivityDrawer } from '../domain/task/ActivityDrawer';
import { toast, Toaster, TooltipProvider } from '../design/feedback';
import { TitleBarSlotContext, useShellCollapsed } from '../design/layout';
import {
  RouteBoundary,
} from './boundary';
import {
  buildCommandList,
  CommandPalette,
  useCommandPalette,
  useObjectCommands,
  type CommandDefinition,
} from './command';
import { routeCrumb } from './routeCrumb';
import {
  MODE_LANDING_PATH,
  RouteBreadcrumb,
  SideNav,
  type DesktopWindowAdapter,
  type ShellNavItemId,
  useShellStore,
  WindowTitleBar,
  workspaceModeForPath,
} from './shell';
import './routeViewport.css';

export interface AppShellProps {
  /**
   * Pins the §8 fold. Omitted, the shell follows the 1100px media query —
   * which `renderToStaticMarkup` cannot observe, so the `markup` project needs
   * this to render the folded frame at all.
   */
  collapsed?: boolean | undefined;
  /**
   * The desktop window. `undefined` resolves the real one lazily, `null` means
   * "no window" (browser dev server). Tests pass their own.
   */
  adapter?: DesktopWindowAdapter | null | undefined;
  /**
   * The rail badges — 「Agent 创作」 and 「任务记录」 in Frame. Empty this round:
   * both counts are server data (phases 3e and 3a).
   */
  badges?: Readonly<Partial<Record<ShellNavItemId, number>>> | undefined;
}

export function AppShell({ collapsed, adapter, badges }: AppShellProps) {
  const location = useLocation();
  const navigate = useNavigate();
  const palette = useCommandPalette();
  const viewportFolded = useShellCollapsed();
  const storedNavCollapsed = useShellStore((state) => state.navCollapsed);
  const storedMode = useShellStore((state) => state.mode);
  const setMode = useShellStore((state) => state.setMode);
  const acknowledgedFailedIds = useShellStore((state) => state.acknowledgedFailedIds);
  const acknowledgeFailedActivities = useShellStore((state) => state.acknowledgeFailedActivities);
  const [activityOpen, setActivityOpen] = useState(false);
  const [studioSlot, setStudioSlot] = useState<HTMLDivElement | null>(null);
  const [activityUnread, setActivityUnread] = useState(0);
  const [paletteQuery, setPaletteQuery] = useState('');
  const mainRef = useRef<HTMLElement>(null);
  const objectCommands = useObjectCommands(paletteQuery, palette.open);
  const hudIcons = useHudIcons();
  const nativeShell = useNativeShell();
  const revealPath = useRevealPath();
  const exportDiagnostics = useExportDiagnostics();
  const importDemos = useImportDemoPaths();
  const createProject = useCreateProject();
  // Shares the exact React Query cache entry with ActivityDrawer (zero extra requests).
  const activityFeed = useTaskFeed({ page: 1, page_size: 50 });
  const activityActiveCount = activityFeed.data?.summary.active ?? 0;
  const activityFailedCount = activityFeed.data?.summary.failed ?? 0;
  const failedActivityIds = useMemo(
    () => (activityFeed.data?.items ?? []).filter((item) => item.status === 'failed').map((item) => item.id),
    [activityFeed.data?.items],
  );
  const unacknowledgedFailedCount = useMemo(() => {
    if (activityFailedCount <= 0) return 0;
    const acknowledged = new Set(acknowledgedFailedIds);
    const seenInFeed = failedActivityIds.filter((id) => acknowledged.has(id)).length;
    return Math.max(0, activityFailedCount - seenInFeed);
  }, [acknowledgedFailedIds, activityFailedCount, failedActivityIds]);
  const viewingTasksRoute = location.pathname === '/tasks' || location.pathname.startsWith('/tasks/');

  useEffect(() => {
    if ((!activityOpen && !viewingTasksRoute) || failedActivityIds.length === 0) return;
    acknowledgeFailedActivities(failedActivityIds);
  }, [acknowledgeFailedActivities, activityOpen, failedActivityIds, viewingTasksRoute]);

  const folded = collapsed ?? viewportFolded;
  /* §8 rule 1: below the breakpoint the rail is an icon rail whatever the
     preference says. The title bar's brand block is the same width as the rail,
     so it is told the resolved state rather than re-deriving it. */
  const navCollapsed = storedNavCollapsed || folded;
  const routeMode = workspaceModeForPath(location.pathname, location.search);
  const mode = routeMode ?? storedMode;

  const crumb = routeCrumb(location.pathname, location.search);
  const focusedProject = /^\/projects\/[^/]+$/u.test(location.pathname);

  useEffect(() => {
    if (routeMode === null) return;
    setMode(routeMode);
  }, [routeMode, setMode]);

  /* A link inside the task drawer (查看成品, 打开作品) is a way out of it:
     the drawer closes when the page underneath changes. */
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- closes the drawer in response to navigation
    setActivityOpen(false);
  }, [location.pathname, location.search]);

  const goTo = (to: string) => {
    void navigate(to);
  };

  const runExportDiagnostics = useCallback(() => {
    exportDiagnostics.mutate(undefined, {
      onSuccess: (report) => {
        toast.success(t`诊断报告已导出`, {
          description: stripVerbatimPaths(report.path),
          ...(nativeShell.available
            ? {
                action: {
                  label: <Trans>定位文件</Trans>,
                  onAction: () => revealPath(report.path),
                },
              }
            : {}),
        });
      },
      onError: (error) => {
        toast.error(t`诊断报告未能导出`, {
          description: dataErrorMessage(error) ?? undefined,
        });
      },
    });
  }, [exportDiagnostics, nativeShell.available, revealPath]);

  const actionCommands = useMemo<readonly CommandDefinition[]>(() => [
    {
      id: 'action.import-demo',
      group: 'action',
      title: msg`导入 Demo`,
      hint: msg({ message: '选择 .dem 文件', context: 'palette-hint' }),
      keywords: ['import', 'demo', 'dem', '导入', '比赛'],
      run: ({ navigate: nav }) => {
        if (!nativeShell.available) {
          nav('/library');
          return;
        }
        void nativeShell
          .chooseFiles({
            title: t`导入 Demo`,
            filters: [{ name: 'CS2 Demo', extensions: ['dem'] }],
          })
          .then((paths) => {
            if (paths.length === 0) return;
            importDemos.mutate(paths, {
              onSuccess: () => {
                toast.success(t`已导入 ${paths.length} 个 Demo`);
                nav('/library');
              },
              onError: (error) => {
                toast.error(t`导入 Demo 失败`, {
                  description: dataErrorMessage(error) ?? undefined,
                });
              },
            });
          })
          .catch((error: unknown) => {
            toast.error(t`无法打开文件选择器`, {
              description: dataErrorMessage(error) ?? undefined,
            });
          });
      },
    },
    {
      id: 'action.new-project',
      group: 'action',
      title: msg`新建空白作品`,
      hint: msg({ message: '立即创建', context: 'palette-hint' }),
      keywords: ['new', 'create', 'project', '新建', '作品', '视频'],
      run: ({ navigate: nav }) => {
        createProject.mutate(
          { name: t`新作品`, width: 1920, height: 1080, fps: 60, source_demo_ids: [] },
          {
            onSuccess: (project) => nav(`/projects/${encodeURIComponent(project.id)}`),
            onError: (error) => {
              toast.error(t`没能新建作品`, {
                description: dataErrorMessage(error) ?? undefined,
              });
            },
          },
        );
      },
    },
    {
      id: 'action.export-diagnostics',
      group: 'action',
      title: msg`导出诊断报告`,
      hint: msg({ message: '排查问题', context: 'palette-hint' }),
      keywords: ['diagnostics', 'export', 'debug', '诊断', '日志'],
      run: () => runExportDiagnostics(),
    },
  ], [createProject, importDemos, nativeShell, runExportDiagnostics]);

  const switchMode = (nextMode: typeof mode) => {
    if (nextMode === mode) return;
    setMode(nextMode);
    void navigate(MODE_LANDING_PATH[nextMode]);
  };

  return (
    <TooltipProvider>
      <GameIconsProvider value={hudIcons}>
        <div
          data-app-shell
          data-shell-folded={String(folded)}
          className="flex h-full min-h-0 flex-col overflow-hidden bg-bg text-text"
        >
          <a
            href="#main-content"
            onClick={(event) => {
              event.preventDefault();
              mainRef.current?.focus();
            }}
            className="sr-only focus:not-sr-only focus:fixed focus:left-3 focus:top-2 focus:z-50 focus:rounded-md focus:bg-bg focus:px-4 focus:py-2 focus:text-accent-700 focus:shadow-[var(--shadow-md)]"
          >
            <Trans>跳到主要内容</Trans>
          </a>
          <WindowTitleBar
            mode={mode}
            onModeChange={switchMode}
            crumb={<RouteBreadcrumb segments={crumb} />}
            navCollapsed={folded ? true : focusedProject ? false : navCollapsed}
            adapter={adapter}
            onOpenCommandPalette={palette.openPalette}
            onOpenActivity={() => setActivityOpen(true)}
            activityUnreadCount={activityUnread}
            activityActiveCount={activityActiveCount}
            activityFailedCount={unacknowledgedFailedCount}
            studioSlot={focusedProject ? setStudioSlot : undefined}
          />

          <div data-shell-row className="flex min-h-0 flex-1">
            {focusedProject ? null : <SideNav mode={mode} collapsed={navCollapsed} badges={badges} />}

            <main
              ref={mainRef}
              id="main-content"
              tabIndex={-1}
              data-shell-main
              className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
            >
              {/* `location.key` changes on every navigation, so leaving a broken
                  route is itself the recovery — without it the caught error would
                  survive onto the next page. */}
              <RouteBoundary
                resetKey={`${location.pathname}${location.search}:${location.key}`}
                onGoHome={() => goTo('/')}
                onExportDiagnostics={runExportDiagnostics}
              >
                <div
                  key={location.pathname}
                  data-route-viewport
                  data-route-path={location.pathname}
                  className="flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden"
                >
                  <TitleBarSlotContext.Provider value={focusedProject ? studioSlot : null}>
                    <Outlet />
                  </TitleBarSlotContext.Provider>
                </div>
              </RouteBoundary>
            </main>

          </div>

          <CommandPalette
            open={palette.open}
            onClose={palette.closePalette}
            navigate={goTo}
            commands={buildCommandList([...actionCommands, ...objectCommands.commands])}
            searchState={objectCommands.status}
            onRetrySearch={objectCommands.retry}
            onQueryChange={setPaletteQuery}
          />

          <ActivityDrawer
            open={activityOpen}
            onClose={() => setActivityOpen(false)}
            onUnreadChange={setActivityUnread}
          />

          {/* Mounted once, at the shell. What belongs in it and what belongs in an
              `Alert` is settled in `design/feedback/Toast`. */}
          <Toaster />
        </div>
      </GameIconsProvider>
    </TooltipProvider>
  );
}
