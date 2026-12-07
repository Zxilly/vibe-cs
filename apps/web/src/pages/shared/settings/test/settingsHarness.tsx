import { screen } from '@testing-library/react';
import type { ReactElement } from 'react';

import type { AppConfig, QuickCheckResponse, StorageStatus } from '../../../../shared/desktop/dto';
import { renderPage } from '../../../../test/renderPage';

export const CONFIG: AppConfig = {
  locale: 'zh-CN',
  theme: 'light',
  update_manifest_url: '',
  data_dir: 'D:\\CS2',
  demo_watch_paths: ['D:\\CS2\\demos'],
  cs2_path: 'E:\\SteamLibrary\\steamapps\\common\\Counter-Strike Global Offensive',
  steam_path: '',
  steam: {
    steam_id: '',
    web_api_key: '',
    authentication_code: '',
    known_share_code: '',
    maximum_results: 20,
  },
  llm: {
    provider: 'openai', model: 'gpt-4.1-mini', base_url: '', api_key: '', prompt: '',
    parameter_style: 'openai', parameters: {},
  },
  /* The service answers whether a secret is set, never the secret — so these
     four booleans are part of the document a write has to send back. */
  steam_has_web_api_key: false,
  steam_has_authentication_code: false,
  steam_has_share_code: false,
  llm_has_api_key: false,
  clear_llm_api_key: false,
  recording: {
    pre_roll_seconds: 1.5,
    post_roll_seconds: 1,
    resolution: '1920x1080',
    fps: 60,
    show_radar: true,
    show_hud: true,
    voice: 'all_players',
    camera_fov: 90,
    viewmodel_fov: 68,
    flash_alpha: 255,
  },
};

export const STORAGE: StorageStatus = {
  data_dir: 'D:\\CS2',
  directory_bytes: 42_000_000_000,
  filesystem_total_bytes: 500_000_000_000,
  filesystem_available_bytes: 218_000_000_000,
  file_count: 1_204,
  directory_count: 18,
  scan_complete: true,
  checked_at: '2026-08-16T09:00:00.000Z',
};

export const CHECKS: QuickCheckResponse = {
  checks: [
    { kind: 'game', state: 'ready', label: 'CS2', detail: '版本 1.40.9.6' },
    { kind: 'hlae', state: 'ready', label: 'HLAE', detail: 'C:/hlae/HLAE.exe' },
    { kind: 'encoder', state: 'missing', label: 'Video encoder', detail: '未探测到编码器' },
  ],
  checked_at: '2026-08-16T08:02:00.000Z',
};

export interface Harness {
  readonly written: AppConfig[];
}

export function renderSettingsSection(
  element: ReactElement,
  overrides: Record<string, unknown> = {},
): Harness {
  const written: AppConfig[] = [];
  const client: Record<string, unknown> = {
    getConfig: () => Promise.resolve(CONFIG),
    updateConfig: (config: AppConfig) => {
      written.push(config);
      return Promise.resolve(config);
    },
    storageStatus: () => Promise.resolve(STORAGE),
    quickCheck: () => Promise.resolve(CHECKS),
    getHlaeStatus: () => Promise.resolve({ available: true, messages: [] }),
    mapGeometryCache: () => Promise.resolve({ files: 0, bytes: 0 }),
    runtimeState: () => Promise.resolve({ version: '0.0.0' }),
    ...overrides,
  };
  renderPage({
    element,
    client,
  });
  return { written };
}

export async function loaded(label: string): Promise<void> {
  await screen.findByText(label);
}
