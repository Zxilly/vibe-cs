/**
 * The fixture backend behind `mockBridge.ts`.
 * Fixture data and route handlers live in cohesive modules under `./mockBackend/*`.
 */

import { mockReplayBinary } from './mockReplay';
import cameraFixture from './fixtures/camera-preview';
import { ANALYSIS_RUN_DETAILS, NAVI_DEMO, analysisOf } from './mockBackend/libraryFixtures';
import { AGENT_STATUS } from './mockBackend/playerSystemFixtures';
import { ROUTES } from './mockBackend/routes';

/** Rejected with when no route matches — same shape as a Rust command failure. */
export class MockRouteMissing extends Error {
  readonly status = 501;
  readonly code = 'MOCK_ROUTE_MISSING';

  constructor(method: string, path: string) {
    super(`浏览器模式没有这条路由的样例数据：${method} ${path}`);
    this.name = 'MockRouteMissing';
  }
}

/** Matches one template against a path, returning its parameters or null. */
function match(template: string, path: string): Record<string, string> | null {
  const wanted = template.split('/');
  const given = path.split('/');
  if (wanted.length !== given.length) return null;
  const params: Record<string, string> = {};
  for (const [index, segment] of wanted.entries()) {
    const actual = given[index] ?? '';
    if (segment.startsWith(':')) {
      params[segment.slice(1)] = decodeURIComponent(actual);
      continue;
    }
    if (segment !== actual) return null;
  }
  return params;
}

export async function handleRoute(method: string, target: string, body: unknown): Promise<unknown> {
  const [path = '', search = ''] = target.split('?');
  const query = new URLSearchParams(search);
  for (const [routeMethod, template, handler] of ROUTES) {
    if (routeMethod !== method) continue;
    const params = match(template, path);
    if (params) return handler({ params, query, body });
  }

  if (method !== 'GET') return body ?? null;

  const missing = new MockRouteMissing(method, path);
  // eslint-disable-next-line no-console
  console.warn(`[mock bridge] 缺少样例数据：${method} ${path} — 在 src/dev/mockBackend/routes.ts 的 ROUTES 里补一条。`);
  throw { status: missing.status, code: missing.code, message: missing.message };
}

/** The handful of Tauri commands that are not `desktop_call`. */
export async function handleCommand(command: string, args: unknown): Promise<unknown> {
  switch (command) {
    case 'agent_status':
      return AGENT_STATUS;
    case 'agent_cancel':
      return true;
    case 'desktop_binary': {
      const path = (args as { path?: unknown } | undefined)?.path;
      if (typeof path === 'string' && path === `/analysis-runs/${cameraFixture.preview.replay.producerRunId}/replay.bin`) {
        const preview = cameraFixture.preview;
        return mockReplayBinary({ tick_rate: preview.tickRate,
          rounds: [{ number: 1, start_tick: preview.startTick, end_tick: preview.endTick }],
          highlights: [{ start_tick: preview.startTick, end_tick: preview.endTick }],
          players: [{ steam_id: preview.playerId, name: 'Target', team: 'A', position: [0, 0, 0] }],
        });
      }
      const runReplayId = typeof path === 'string' ? /^\/analysis-runs\/([^/]+)\/replay\.bin$/u.exec(path)?.[1] : undefined;
      if (runReplayId !== undefined) {
        const detail = ANALYSIS_RUN_DETAILS[decodeURIComponent(runReplayId)];
        return mockReplayBinary(analysisOf(detail?.run.demo_id ?? NAVI_DEMO));
      }
      const demoId = typeof path === 'string' ? /^\/demos\/([^/]+)\/replay\.bin$/u.exec(path)?.[1] : undefined;
      return demoId === undefined ? new ArrayBuffer(0) : mockReplayBinary(analysisOf(decodeURIComponent(demoId)));
    }
    default:
      break;
  }

  if (command.startsWith('plugin:')) return null;

  // eslint-disable-next-line no-console
  console.warn(`[mock bridge] 未实现的命令：${command}`, args);
  throw {
    status: 501,
    code: 'MOCK_COMMAND_MISSING',
    message: `浏览器模式没有实现命令 ${command}。`,
  };
}
