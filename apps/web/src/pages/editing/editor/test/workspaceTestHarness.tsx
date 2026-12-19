import { fireEvent, screen, within } from '@testing-library/react';
import { StrictMode } from 'react';
import { afterEach, beforeEach, vi } from 'vitest';

import type { NativeShell } from '../../../../data/nativeShell';
import type {
  AgentSession,
  MediaAsset,
  Project,
  ProjectChangeGroup,
  ProjectDeliveryGate,
} from '../../../../shared/desktop/dto';
import { renderPage } from '../../../../test/renderPage';
// Preload the lazy AgentPanel chunk during Vitest's import phase so cold ESM
// transform of react-markdown/remark-gfm does not count against test #1's timeout.
import { resetAgentStore } from '../../../../domain/agent/agentStore';
import { AgentPanel } from '../../../../domain/editing/ProjectAgentPanel';
import {
  PROJECT_EDITING_LENS_KEY,
  type ProjectEditingLens,
} from '../../../../domain/editing/projectWorkspaceLayout';
import { ProjectWorkspacePage } from '../ProjectWorkspacePage';
import { deliveryGateFor, PROJECT } from './workspaceFixtures';

export const preloadedAgentPanel = AgentPanel;

export function registerWorkspaceTestHooks(): void {
  afterEach(() => {
    if (Object.prototype.hasOwnProperty.call(document, 'elementFromPoint')) {
      Reflect.deleteProperty(document, 'elementFromPoint');
    }
  });

  beforeEach(() => {
    globalThis.localStorage.clear();
    resetAgentStore();
  });
}

export function mediaDragTransfer(): DataTransfer {
  const values = new Map<string, string>();
  return {
    effectAllowed: 'none',
    dropEffect: 'none',
    get types() { return [...values.keys()]; },
    files: [] as unknown as FileList,
    items: [] as unknown as DataTransferItemList,
    clearData: (format?: string) => {
      if (format === undefined) values.clear();
      else values.delete(format);
    },
    getData: (format: string) => values.get(format) ?? '',
    setData: (format: string, data: string) => { values.set(format, data); },
    setDragImage: () => undefined,
  };
}

export function mediaDragEvent(
  type: 'dragstart' | 'dragover' | 'drop',
  dataTransfer: DataTransfer,
  options: { readonly clientX?: number; readonly ctrlKey?: boolean } = {},
): MouseEvent {
  const event = new MouseEvent(type, {
    bubbles: true,
    cancelable: true,
    clientX: options.clientX ?? 0,
    ctrlKey: options.ctrlKey ?? false,
  });
  Object.defineProperty(event, 'dataTransfer', { value: dataTransfer });
  return event;
}

export function showAdvancedTimeline(): void {
  const toggle = screen.getByRole('button', { name: '高级时间轴操作' });
  if (toggle.getAttribute('aria-expanded') === 'false') fireEvent.click(toggle);
}

export function openTimelineCommands(): void {
  showAdvancedTimeline();
  fireEvent.pointerDown(screen.getByRole('button', { name: '剪辑操作' }), { button: 0, ctrlKey: false });
}

export function runTimelineCommand(name: string): void {
  openTimelineCommands();
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function openMarkerCommands(): void {
  showAdvancedTimeline();
  fireEvent.pointerDown(screen.getByRole('button', { name: '标记操作' }), { button: 0, ctrlKey: false });
}

export function runMarkerCommand(name: string): void {
  openMarkerCommands();
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function openAddCommands(): void {
  showAdvancedTimeline();
  fireEvent.pointerDown(screen.getByRole('button', { name: '添加到时间轴' }), { button: 0, ctrlKey: false });
}

export function runAddCommand(name: string): void {
  openAddCommands();
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function selectTimelineTool(name: string): void {
  const visible = screen.queryByRole('button', { name });
  if (visible !== null) {
    fireEvent.click(visible);
    return;
  }
  fireEvent.pointerDown(screen.getByRole('button', { name: '高级工具' }), { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function runWorkspaceLayoutCommand(name: string): void {
  fireEvent.pointerDown(screen.getByRole('button', { name: '工作区布局' }), { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function showWorkspacePanel(name: string): void {
  runWorkspaceLayoutCommand('显示与隐藏面板…');
  const dialog = screen.getByRole('dialog', { name: '工作区面板' });
  const show = within(dialog).queryByRole('button', { name: `显示 ${name}` });
  if (show !== null) fireEvent.click(show);
  fireEvent.click(within(dialog).getByRole('button', { name: '关闭抽屉' }));
}

export function runProjectCommand(name: string): void {
  fireEvent.pointerDown(screen.getByRole('button', { name: '更多作品操作' }), { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function openDisplayCommands(): void {
  showAdvancedTimeline();
  fireEvent.pointerDown(screen.getByRole('button', { name: '时间轴显示设置' }), { button: 0, ctrlKey: false });
}

export function runTrackCommand(trackName: string, name: string): void {
  fireEvent.pointerDown(screen.getByRole('button', { name: `轨道操作 ${trackName}` }), { button: 0, ctrlKey: false });
  fireEvent.click(screen.getByRole('menuitem', { name }));
}

export function stepTimelineFrames(playhead: HTMLElement, frames: number): void {
  const key = frames >= 0 ? 'ArrowRight' : 'ArrowLeft';
  let remaining = Math.abs(frames);
  while (remaining >= 5) {
    fireEvent.keyDown(playhead, { key, shiftKey: true });
    remaining -= 5;
  }
  while (remaining > 0) {
    fireEvent.keyDown(playhead, { key });
    remaining -= 1;
  }
}

export function stepTimelineSeconds(playhead: HTMLElement, seconds: number, fps = 60): void {
  stepTimelineFrames(playhead, Math.round(seconds * fps));
}

export async function openSourcePreview() {
  fireEvent.click(await screen.findByRole('tab', { name: '源预览' }));
}

export function renderWorkspace({
  createProject,
  strictMode = false,
  applyProjectPatch = vi.fn(),
  revertProjectChangeGroup = vi.fn(),
  session = null,
  groups = [],
  assets = [],
  agentConfigured = true,
  project = PROJECT,
  deliveryGate = deliveryGateFor(project),
  getProjectDeliveryGate,
  getProject,
  getActivity,
  listActivities,
  listMediaAssets,
  startProjectRecording,
  exportProject,
  listProjectExportChains,
  cancelProjectExportChain,
  cancelExportJob,
  relinkMediaAsset,
  deleteMediaAsset,
  replaceMediaAssetMarkers,
  generateMediaProxy,
  cleanupMediaProxies,
  listProjectRenderPreviews,
  renderProjectPreview,
  clearProjectRenderPreviews,
  listProjects,
  listNestedSequenceMedia,
  createNestedSequence,
  refreshNestedSequence,
  createMulticam,
  switchMulticamAngle,
  streamAgentChat,
  appendAgentSessionEntry,
  cancelAgentChat,
  listAgentSessions,
  listDemos,
  getAnalysis,
  lens = 'multitrack',
  route,
  shell,
}: {
  readonly createProject?: ReturnType<typeof vi.fn>;
  readonly strictMode?: boolean;
  readonly applyProjectPatch?: ReturnType<typeof vi.fn>;
  readonly revertProjectChangeGroup?: ReturnType<typeof vi.fn>;
  readonly session?: AgentSession | null;
  readonly groups?: readonly ProjectChangeGroup[];
  readonly assets?: readonly MediaAsset[];
  readonly agentConfigured?: boolean;
  readonly project?: Project;
  readonly deliveryGate?: ProjectDeliveryGate;
  readonly getProjectDeliveryGate?: ReturnType<typeof vi.fn>;
  readonly getProject?: ((projectId: string) => Promise<Project>) | undefined;
  readonly getActivity?: ReturnType<typeof vi.fn> | undefined;
  readonly listActivities?: ReturnType<typeof vi.fn> | undefined;
  readonly listMediaAssets?: ReturnType<typeof vi.fn> | undefined;
  readonly startProjectRecording?: ReturnType<typeof vi.fn> | undefined;
  readonly exportProject?: ReturnType<typeof vi.fn> | undefined;
  readonly listProjectExportChains?: ReturnType<typeof vi.fn> | undefined;
  readonly cancelProjectExportChain?: ReturnType<typeof vi.fn> | undefined;
  readonly cancelExportJob?: ReturnType<typeof vi.fn> | undefined;
  readonly relinkMediaAsset?: ReturnType<typeof vi.fn> | undefined;
  readonly deleteMediaAsset?: ReturnType<typeof vi.fn> | undefined;
  readonly replaceMediaAssetMarkers?: ReturnType<typeof vi.fn> | undefined;
  readonly generateMediaProxy?: ReturnType<typeof vi.fn> | undefined;
  readonly cleanupMediaProxies?: ReturnType<typeof vi.fn> | undefined;
  readonly listProjectRenderPreviews?: ReturnType<typeof vi.fn> | undefined;
  readonly renderProjectPreview?: ReturnType<typeof vi.fn> | undefined;
  readonly clearProjectRenderPreviews?: ReturnType<typeof vi.fn> | undefined;
  readonly listProjects?: ReturnType<typeof vi.fn> | undefined;
  readonly listNestedSequenceMedia?: ReturnType<typeof vi.fn> | undefined;
  readonly createNestedSequence?: ReturnType<typeof vi.fn> | undefined;
  readonly refreshNestedSequence?: ReturnType<typeof vi.fn> | undefined;
  readonly createMulticam?: ReturnType<typeof vi.fn> | undefined;
  readonly switchMulticamAngle?: ReturnType<typeof vi.fn> | undefined;
  readonly streamAgentChat?: ReturnType<typeof vi.fn> | undefined;
  readonly appendAgentSessionEntry?: ReturnType<typeof vi.fn> | undefined;
  readonly cancelAgentChat?: ReturnType<typeof vi.fn> | undefined;
  readonly listAgentSessions?: ReturnType<typeof vi.fn> | undefined;
  readonly listDemos?: ReturnType<typeof vi.fn> | undefined;
  readonly getAnalysis?: ReturnType<typeof vi.fn> | undefined;
  readonly lens?: ProjectEditingLens | undefined;
  readonly route?: string | undefined;
  readonly shell?: NativeShell | undefined;
} = {}) {
  if (globalThis.localStorage.getItem(PROJECT_EDITING_LENS_KEY) === null && lens !== 'quick') {
    globalThis.localStorage.setItem(PROJECT_EDITING_LENS_KEY, lens);
  }
  return renderPage({
    element: strictMode ? <StrictMode><ProjectWorkspacePage /></StrictMode> : <ProjectWorkspacePage />,
    client: {
      ...(createProject === undefined ? {} : { createProject }),
      listProjects: listProjects ?? (() => Promise.resolve([project])),
      getProject: getProject ?? (() => Promise.resolve(project)),
      getProjectDeliveryGate: getProjectDeliveryGate ?? (() => Promise.resolve(deliveryGate)),
      ...(getActivity === undefined ? {} : { getActivity }),
      listActivities: listActivities ?? (() => Promise.resolve({ items: [], total: 0, page: 1, page_size: 20, summary: { total: 0, active: 0, failed: 0, completed: 0, cancelled: 0 } })),
      ...(startProjectRecording === undefined ? {} : { startProjectRecording }),
      ...(exportProject === undefined ? {} : { exportProject }),
      listProjectExportChains: listProjectExportChains ?? (() => Promise.resolve([])),
      ...(cancelProjectExportChain === undefined ? {} : { cancelProjectExportChain }),
      ...(cancelExportJob === undefined ? {} : { cancelExportJob }),
      listProjectChangeGroups: () => Promise.resolve(groups),
      listMediaAssets: listMediaAssets ?? (() => Promise.resolve({ items: assets })),
      ...(relinkMediaAsset === undefined ? {} : { relinkMediaAsset }),
      ...(deleteMediaAsset === undefined ? {} : { deleteMediaAsset }),
      ...(replaceMediaAssetMarkers === undefined ? {} : { replaceMediaAssetMarkers }),
      ...(generateMediaProxy === undefined ? {} : { generateMediaProxy }),
      ...(cleanupMediaProxies === undefined ? {} : { cleanupMediaProxies }),
      listProjectRenderPreviews: listProjectRenderPreviews ?? (() => Promise.resolve([])),
      ...(renderProjectPreview === undefined ? {} : { renderProjectPreview }),
      ...(clearProjectRenderPreviews === undefined ? {} : { clearProjectRenderPreviews }),
      listNestedSequenceMedia: listNestedSequenceMedia ?? (() => Promise.resolve([])),
      ...(createNestedSequence === undefined ? {} : { createNestedSequence }),
      ...(refreshNestedSequence === undefined ? {} : { refreshNestedSequence }),
      ...(createMulticam === undefined ? {} : { createMulticam }),
      ...(switchMulticamAngle === undefined ? {} : { switchMulticamAngle }),
      ...(streamAgentChat === undefined ? {} : { streamAgentChat }),
      ...(appendAgentSessionEntry === undefined ? {} : { appendAgentSessionEntry }),
      ...(cancelAgentChat === undefined ? {} : { cancelAgentChat }),
      agentStatus: () => Promise.resolve({ runtimeAvailable: true, configured: agentConfigured, provider: agentConfigured ? 'test' : '', model: agentConfigured ? 'test' : '', streaming: true }),
      listAgentSessions: listAgentSessions ?? (() => Promise.resolve({
        items: session === null
          ? []
          : [{ id: session.id, title: session.title, created_at: session.created_at, updated_at: session.updated_at, entry_count: session.entries.length }],
        total: session === null ? 0 : 1,
        page: 1,
        page_size: 30,
      })),
      ...(listDemos === undefined ? {} : { listDemos }),
      ...(getAnalysis === undefined ? {} : { getAnalysis }),
      ...(session === null ? {} : { getAgentSession: () => Promise.resolve(session) }),
      applyProjectPatch,
      revertProjectChangeGroup,
    },
    route: route ?? `/projects/${project.id}${session === null ? '' : `?session=${session.id}`}`,
    pattern: '/projects/:projectId',
    shell,
  });
}
