import { fireEvent, screen } from '@testing-library/react';

import { ActivityDrawer } from '../../../../domain/task/ActivityDrawer';
import type { OutputItem, OutputPage } from '../../../../shared/desktop/dto';
import type { ActivityFeed, ActivityItem } from '../../../../shared/desktop/viewModels';
import { renderPage } from '../../../../test/renderPage';

export const RUNNING: ActivityItem = {
  id: 'recording:job-1',
  kind: 'recording',
  subtype: null,
  job_id: 'job-1',
  context_id: 'demo-1',
  project_id: null,
  subject: 'Kael_Mirage_1v3',
  status: 'running',
  stage: 'recording.stage.capturing',
  progress_percent: null,
  completed_units: 3,
  total_units: 5,
  unit: 'stages',
  error: null,
  failure: null,
  created_at: '2026-08-15T09:05:00.000Z',
  updated_at: '2026-08-15T09:09:00.000Z',
  available_actions: ['cancel', 'open_outputs'],
};

export const OUTPUT: OutputItem = {
  id: 'out-1',
  output_kind: 'recording',
  media_kind: 'clip',
  title: 'Kael 1v3',
  path: 'D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4',
  file_name: 'Kael_Mirage_1v3.mp4',
  status: 'completed',
  progress: 1,
  availability: 'present',
  managed: true,
  mutable: true,
  size_bytes: 186_000_000,
  media: {
    width: 1920,
    height: 1080,
    duration_seconds: 8.75,
    frame_rate: '60',
    video_codec: 'h264',
    audio_codec: 'aac',
  },
  project_id: null,
  project_revision: null,
  demo_id: 'demo-1',
  error: null,
  created_at: '2026-08-15T09:12:00.000Z',
  updated_at: '2026-08-15T09:12:00.000Z',
};

export const FEED: ActivityFeed = {
  items: [RUNNING],
  total: 1,
  page: 1,
  page_size: 50,
  summary: { total: 1, active: 1, failed: 0, completed: 0, cancelled: 0 },
};

export const OUTPUTS: OutputPage = {
  items: [OUTPUT],
  total: 34,
  page: 1,
  page_size: 12,
  scan_limited: false,
};

export interface DeliveryStubs {
  readonly cancelled: string[];
  readonly feedCalls: () => number;
  readonly client: Record<string, unknown>;
}

export function deliveryStubs(): DeliveryStubs {
  const cancelled: string[] = [];
  let feedCalls = 0;

  return {
    cancelled,
    feedCalls: () => feedCalls,
    client: {
      listActivities: () => {
        feedCalls += 1;
        return Promise.resolve(FEED);
      },
      listOutputs: () => Promise.resolve(OUTPUTS),
      storageStatus: () =>
        Promise.resolve({
          data_dir: 'D:\\vibe',
          directory_bytes: 1,
          filesystem_total_bytes: 500_000_000_000,
          filesystem_available_bytes: 218_000_000_000,
          file_count: 1,
          directory_count: 1,
          scan_complete: true,
          checked_at: '2026-08-15T09:00:00.000Z',
        }),
      cancelRecordingJob: (id: string) => {
        cancelled.push(id);
        return Promise.resolve(undefined);
      },
    },
  };
}

/** Radix opens its menu on pointer down, not on click. */
export async function chooseRowAction(title: string, action: string): Promise<void> {
  fireEvent.pointerDown(await screen.findByRole('button', { name: `${title} 的更多操作` }), { button: 0, ctrlKey: false });
  fireEvent.click(await screen.findByRole('menuitem', { name: action }));
}

export function renderActivity(client: Record<string, unknown>) {
  return renderPage({
    element: <ActivityDrawer open onClose={() => undefined} onUnreadChange={() => undefined} />,
    client,
  });
}
