/*
 * `interaction` project — command palette (`Ctrl K`), object search, and crash-screen action wiring.
 */

import { act, fireEvent, waitFor } from '@testing-library/react';
import { createMemoryRouter, RouterProvider } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { DesktopClientProvider, type DesktopClient } from '../data/desktopClient';
import { stubMatchMedia, type MatchMediaStub } from '../design/layout/collapse.testing';
import type { Project } from '../shared/desktop/dto';
import { renderInteractive } from '../test/render';
import { AppShell } from './AppShell';
import { resetShellStore, useShellStore } from './shell/shellStore';
import { COLOGNE, objectSearchClient, shellRouter } from './test/appShellTestHarness';

let media: MatchMediaStub | null = null;

beforeEach(() => {
  resetShellStore();
  useShellStore.getState().completeOnboarding();
});

afterEach(() => {
  media?.restore();
  media = null;
});

describe('AppShell — Ctrl K', () => {
  it('lets keyboard users bypass window chrome and navigation', () => {
    media = stubMatchMedia(false);
    const { getByRole } = renderInteractive(<RouterProvider router={shellRouter()} />);
    const skip = getByRole('link', { name: '跳到主要内容' });
    skip.focus();
    fireEvent.click(skip);
    expect(document.activeElement).toBe(getByRole('main'));
    expect(getByRole('main').textContent).toContain('资料库内容');
  });

  it('opens the command palette from anywhere in the shell and Esc closes it', async () => {
    media = stubMatchMedia(false);
    renderInteractive(<RouterProvider router={shellRouter()} />);

    expect(document.querySelector('[data-overlay="command-palette"]')).toBeNull();

    fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
    expect(document.querySelector('[data-overlay="command-palette"]')).not.toBeNull();

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(document.querySelector('[data-overlay="command-palette"]')).toBeNull();
  });

  it('yields Ctrl K inside /projects/:id Studio routes and opens on Ctrl+Shift+P instead', async () => {
    media = stubMatchMedia(false);
    const onStudioSplit = vi.fn();
    const StudioStub = () => {
      return (
        <div
          tabIndex={0}
          data-studio-stub=""
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
              onStudioSplit();
            }
          }}
        >
          剪辑画布
        </div>
      );
    };
    const router = createMemoryRouter(
      [
        {
          path: '/',
          element: (
            <DesktopClientProvider client={objectSearchClient() as DesktopClient}>
              <AppShell adapter={null} />
            </DesktopClientProvider>
          ),
          children: [{ path: 'projects/:projectId', element: <StudioStub /> }],
        },
      ],
      { initialEntries: ['/projects/proj-1'] },
    );
    const { container } = renderInteractive(<RouterProvider router={router} />);
    const stub = container.querySelector('[data-studio-stub]') as HTMLElement;
    stub.focus();

    fireEvent.keyDown(stub, { key: 'k', ctrlKey: true });
    expect(document.querySelector('[data-overlay="command-palette"]')).toBeNull();
    expect(onStudioSplit).toHaveBeenCalledTimes(1);

    fireEvent.keyDown(document, { key: 'P', ctrlKey: true, shiftKey: true });
    expect(document.querySelector('[data-overlay="command-palette"]')).not.toBeNull();

    fireEvent.keyDown(document, { key: 'p', ctrlKey: true, shiftKey: true });
    expect(document.querySelector('[data-overlay="command-palette"]')).toBeNull();
  });

  it('opens from the title bar field as well', async () => {
    media = stubMatchMedia(false);
    const { container } = renderInteractive(<RouterProvider router={shellRouter()} />);

    fireEvent.click(container.querySelector<HTMLButtonElement>('[data-titlebar-command]') as HTMLElement);

    expect(document.querySelector('[data-overlay="command-palette"]')).not.toBeNull();
  });

  it('navigates when a page command is run', async () => {
    media = stubMatchMedia(false);
    const router = shellRouter();
    const { container } = renderInteractive(<RouterProvider router={router} />);

    fireEvent.click(container.querySelector<HTMLButtonElement>('[data-titlebar-command]') as HTMLElement);
    const search = document.querySelector('input[role="combobox"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: '选手目录' } });
    // 「回车执行首条」 — the artboard's own contract for the palette.
    fireEvent.keyDown(search, { key: 'Enter' });

    expect(router.state.location.pathname).toBe('/players');
    expect(router.state.location.search).toBe('');
    expect(document.querySelector('[data-overlay="command-palette"]')).toBeNull();
  });

  it('finds the reader’s own objects — a project typed by name opens its workspace', async () => {
    media = stubMatchMedia(false);
    const router = shellRouter('/library', objectSearchClient());
    const { container } = renderInteractive(<RouterProvider router={router} />);

    fireEvent.click(container.querySelector<HTMLButtonElement>('[data-titlebar-command]') as HTMLElement);
    const search = document.querySelector('input[role="combobox"]') as HTMLInputElement;
    fireEvent.change(search, { target: { value: 'Cologne' } });

    const row = await waitFor(() => {
      const found = document.querySelector(`[data-command-id="project.${COLOGNE.id}"]`);
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    expect(row.textContent).toContain('NiKo · Cologne BO5 · 3分钟');

    fireEvent.keyDown(search, { key: 'Enter' });
    expect(router.state.location.pathname).toBe(`/projects/${COLOGNE.id}`);
  });

  it('waits for object reads before declaring that a query has no matches', async () => {
    media = stubMatchMedia(false);
    let resolveProjects!: (projects: Project[]) => void;
    const projects = new Promise<Project[]>((resolve) => { resolveProjects = resolve; });
    const router = shellRouter('/library', objectSearchClient({ listProjects: () => projects }));
    const { getByRole, getByText, queryByText } = renderInteractive(<RouterProvider router={router} />);

    fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
    fireEvent.change(getByRole('combobox'), { target: { value: 'Cologne' } });

    expect(getByText('正在搜索比赛、选手和作品…')).toBeTruthy();
    expect(queryByText('没有匹配的结果')).toBeNull();

    await act(async () => { resolveProjects([]); });
    await waitFor(() => expect(getByText('没有匹配的结果')).toBeTruthy());
    expect(queryByText('正在搜索比赛、选手和作品…')).toBeNull();
  });

  it('reports a rejected object read and retries it without closing or clearing the query', async () => {
    media = stubMatchMedia(false);
    let resolveRetry!: (projects: Project[]) => void;
    const retriedProjects = new Promise<Project[]>((resolve) => { resolveRetry = resolve; });
    const listProjects = vi.fn()
      .mockRejectedValueOnce(new Error('project read unavailable'))
      .mockImplementationOnce(() => retriedProjects);
    const router = shellRouter('/library', objectSearchClient({ listProjects }));
    const { getByRole, getByText, queryByText } = renderInteractive(<RouterProvider router={router} />);

    fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
    const search = getByRole('combobox') as HTMLInputElement;
    fireEvent.change(search, { target: { value: 'Cologne' } });

    await waitFor(() => expect(getByText('搜索结果未能完整加载')).toBeTruthy());
    expect(queryByText('没有匹配的结果')).toBeNull();
    const retry = getByRole('button', { name: '重试搜索' });
    retry.focus();
    fireEvent.click(retry);
    await waitFor(() => expect(getByText('正在搜索比赛、选手和作品…')).toBeTruthy());
    expect(search.value).toBe('Cologne');
    expect(document.activeElement).toBe(search);

    await act(async () => { resolveRetry([COLOGNE]); });
    await waitFor(() => expect(getByRole('option', { name: /NiKo · Cologne/u })).toBeTruthy());
    expect(queryByText('搜索结果未能完整加载')).toBeNull();
    expect(listProjects).toHaveBeenCalledTimes(2);
    fireEvent.keyDown(search, { key: 'Enter' });
    expect(router.state.location.pathname).toBe(`/projects/${COLOGNE.id}`);
  });

  it('registers real action commands in the 动作 group and wires crash-screen diagnostics export', async () => {
    media = stubMatchMedia(false);
    const exportDiagnostics = vi.fn(async () => ({
      path: 'D:\\VibeCS\\diagnostics.zip',
      created_at: '2026-12-06T00:00:00Z',
      contains_secrets: false,
    }));
    const Bomb = () => {
      throw new Error('boom');
    };
    const router = createMemoryRouter(
      [
        {
          path: '/',
          element: (
            <DesktopClientProvider client={objectSearchClient({ exportDiagnostics }) as DesktopClient}>
              <AppShell adapter={null} />
            </DesktopClientProvider>
          ),
          children: [
            { index: true, element: <span data-page="home">工作台内容</span> },
            { path: 'crash', element: <Bomb /> },
          ],
        },
      ],
      { initialEntries: ['/'] },
    );

    const { getByRole, findByText } = renderInteractive(<RouterProvider router={router} />);
    fireEvent.keyDown(document, { key: 'k', ctrlKey: true });
    expect(document.querySelector('[data-command-id="action.import-demo"]')).not.toBeNull();
    expect(document.querySelector('[data-command-id="action.new-project"]')).not.toBeNull();
    expect(document.querySelector('[data-command-id="action.export-diagnostics"]')).not.toBeNull();
    fireEvent.keyDown(document, { key: 'Escape' });

    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    try {
      await act(async () => {
        await router.navigate('/crash');
      });
      fireEvent.click(getByRole('button', { name: '导出诊断' }));
      expect(await findByText('诊断报告已导出')).toBeTruthy();
      expect(exportDiagnostics).toHaveBeenCalledTimes(1);
    } finally {
      errorSpy.mockRestore();
    }
  });
});
