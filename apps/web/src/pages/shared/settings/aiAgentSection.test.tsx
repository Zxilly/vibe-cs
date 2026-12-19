import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { describe, expect, it } from 'vitest';

import { renderMarkup } from '../../../test/render';
import { AiAgentSection } from './AiAgentSection';
import { SettingsPage } from './SettingsPage';

function section(): string {
  return renderMarkup(<AiAgentSection />);
}

function settingsAt(url: string): string {
  return renderMarkup(
    <MemoryRouter initialEntries={[url]}>
      <Routes>
        <Route path="/settings" element={<SettingsPage />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe('lean AI & Agent settings section', () => {
  it('draws only 模型 and 对话历史 without fake locked toggles or retention bloat', () => {
    const html = section();
    expect(html).toContain('模型');
    expect(html).toContain('对话历史');
    expect(html).toContain('data-setting-action="clear"');
    expect(html).not.toContain('操作确认');
    expect(html).not.toContain('保留多久');
    expect(html).not.toContain('立即应用');
  });

  it('shows a 2x2 model field skeleton grid and disables clear action while pending', () => {
    const html = section();
    expect(html).toContain('aria-busy="true"');
    expect(html).toContain('data-model-skeleton=""');
    expect(html).toContain('sm:grid-cols-2');
    expect(html).toMatch(/disabled=""[^>]*data-setting-action="clear"|data-setting-action="clear"[^>]*disabled=""/u);
  });
});

describe('the settings seam', () => {
  it('mounts the section at ?section=ai', () => {
    const html = settingsAt('/settings?section=ai');
    expect(html).toContain('data-settings-section="ai"');
    expect(html).toContain('AI 与 Agent');
  });

  it('renders each section’s own body, and never the AI one by accident', () => {
    for (const [id, marker] of [
      ['app', '外观与语言'],
      ['files', '监听目录'],
      ['game', '录制默认值'],
      ['advanced', '依赖检查'],
    ] as const) {
      const html = settingsAt(`/settings?section=${id}`);
      expect(html).toContain(marker);
      expect(html).not.toContain('data-settings-section="ai"');
    }
  });

  it('keeps the five sections reachable from the rail', () => {
    const html = settingsAt('/settings');
    expect(html).toContain('data-subnav="rail"');
    for (const id of ['app', 'files', 'game', 'ai', 'advanced']) {
      expect(html).toContain(`data-subnav-item="${id}"`);
    }
  });
});
