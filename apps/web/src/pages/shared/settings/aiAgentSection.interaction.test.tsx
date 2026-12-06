/*
 * Interaction tests for 设置 · AI 与 Agent's stored controls — the ones that
 * only exist once `getAgentWorkspaceSettings` has answered.
 *
 * What is pinned is the shape of the write: `updateAgentWorkspaceSettings`
 * replaces the whole document, so a row that sent only its own field would
 * silently reset every other one.
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { unavailableNativeShell, type NativeShell } from '../../../data/nativeShell';
import type { AgentWorkspaceSettings, LlmConfig } from '../../../shared/desktop/dto';
import { renderPage } from '../../../test/renderPage';
import { AiAgentSection } from './AiAgentSection';

const SETTINGS: AgentWorkspaceSettings = {
  session_retention: { mode: 'recent_count', count: 50 },
  show_evidence_reads: true,
  /* The service's own default, which no fixed set of stops used to contain. */
  default_video_seconds: 180,
  default_camera_style: 'pov',
  commentary_tone: 'professional',
};

function render(overrides: Record<string, unknown> = {}, shell?: Partial<NativeShell>) {
  const written: AgentWorkspaceSettings[] = [];
  renderPage({
    element: <AiAgentSection />,
    ...(shell === undefined ? {} : { shell: { ...unavailableNativeShell, ...shell } }),
    client: {
      getConfig: () => new Promise(() => {}),
      getAgentWorkspaceSettings: () => Promise.resolve(SETTINGS),
      getAgentSessionStorage: () => Promise.resolve({
        session_count: 2,
        entry_count: 9,
        conversation_bytes: 1024,
        oldest_session_at: null,
        newest_session_at: null,
      }),
      updateAgentWorkspaceSettings: (next: AgentWorkspaceSettings) => {
        written.push(next);
        return Promise.resolve(next);
      },
      ...overrides,
    },
  });
  return { written };
}

const LLM: LlmConfig = {
  provider: 'openai', model: 'test-model', base_url: 'https://example.com/v1', api_key: '',
  prompt: '', parameter_style: 'openai', parameters: {},
};

describe('model connection feedback', () => {
  it('describes the parameters actually in use and returns to defaults when overrides are cleared', async () => {
    render({ getConfig: async () => ({ llm: LLM, llm_has_api_key: true }) });
    await screen.findByText('使用提供方默认值');
    fireEvent.click(screen.getByText('请求参数'));

    fireEvent.change(screen.getByLabelText('Temperature'), { target: { value: '0.7' } });

    expect(screen.getByText('1 项自定义')).not.toBeNull();
    expect(screen.queryByText('使用提供方默认值')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '恢复提供方默认值' }));

    expect(screen.getByText('使用提供方默认值')).not.toBeNull();
    expect(screen.queryByText('1 项自定义')).toBeNull();
  });

  it('clears the previous successful test when the model changes', async () => {
    const testLlm = vi.fn().mockResolvedValue({
      ok: true, provider: 'openai', model: 'test-model',
      capabilities: { protocol: 'openai', chat: true, stream: true, tools: true },
    });
    render({ getConfig: async () => ({ llm: LLM, llm_has_api_key: true }), testLlm });
    fireEvent.click(await screen.findByRole('button', { name: '测试连接' }));
    await screen.findByText(/连接正常/u);

    fireEvent.change(screen.getByRole('textbox', { name: /^模型/u }), { target: { value: 'another-model' } });

    expect(screen.queryByText(/连接正常/u)).toBeNull();
    expect(testLlm).toHaveBeenCalledTimes(1);
  });

  it('associates invalid JSON with its field and removes a stale connection retry', async () => {
    const testLlm = vi.fn().mockRejectedValue(new Error('Connection refused'));
    render({ getConfig: async () => ({ llm: LLM, llm_has_api_key: true }), testLlm });
    fireEvent.click(await screen.findByRole('button', { name: '测试连接' }));
    await screen.findByRole('button', { name: '重试' });

    fireEvent.click(screen.getByText('请求参数'));
    const json = screen.getByLabelText('完整参数 JSON');
    fireEvent.change(json, { target: { value: '{invalid' } });

    expect(json.getAttribute('aria-invalid')).toBe('true');
    const messageId = json.getAttribute('aria-describedby');
    expect(messageId).not.toBeNull();
    expect(document.getElementById(messageId!)?.textContent).toContain('请输入有效的 JSON 对象');
    await waitFor(() => expect(screen.queryByRole('button', { name: '重试' })).toBeNull());
    const test = screen.getByRole('button', { name: '测试连接' });
    expect(test.hasAttribute('disabled')).toBe(true);
    fireEvent.click(test);
    expect(testLlm).toHaveBeenCalledTimes(1);
  });
});

describe('默认成片时长', () => {
  it('shows the stored value itself, whatever it is', async () => {
    render();
    const field = await screen.findByLabelText<HTMLInputElement>('默认成片时长');
    expect(field.value).toBe('180');
    expect(document.body.textContent).not.toContain('不在上面这几档里');
  });

  it('commits a new length on blur as one whole document', async () => {
    const { written } = render();
    const field = await screen.findByLabelText('默认成片时长');

    fireEvent.change(field, { target: { value: '45' } });
    expect(written).toHaveLength(0);
    fireEvent.blur(field);

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toEqual({ ...SETTINGS, default_video_seconds: 45 });
  });

  it('refuses a length outside the service range at the field and keeps the draft', async () => {
    const { written } = render();
    const field = await screen.findByLabelText<HTMLInputElement>('默认成片时长');

    fireEvent.change(field, { target: { value: '4000' } });
    fireEvent.blur(field);

    expect(document.body.textContent).toContain('5 到 3600');
    expect(field.value).toBe('4000');
    expect(field.getAttribute('aria-invalid')).toBe('true');
    expect(written).toHaveLength(0);
  });

  it('writes nothing when the field is left unchanged', async () => {
    const { written } = render();
    const field = await screen.findByLabelText('默认成片时长');

    fireEvent.blur(field);

    expect(written).toHaveLength(0);
  });

  it('commits a new length when pressing Enter', async () => {
    const { written } = render();
    const field = await screen.findByLabelText('默认成片时长');

    fireEvent.change(field, { target: { value: '90' } });
    fireEvent.keyDown(field, { key: 'Enter' });

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toEqual({ ...SETTINGS, default_video_seconds: 90 });
  });
});

describe('conversation export, retention guards, and API key clearing', () => {
  it('saves exported conversations through the desktop save dialog and ignores cancelled saves', async () => {
    const exportAgentSessions = vi.fn().mockResolvedValue({
      exported_at: '2026-08-15T10:00:00Z',
      settings: SETTINGS,
      sessions: [{ id: 's-1' }],
    });
    const saveBytes = vi.fn()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce('D:\\backups\\agent-sessions.json');

    render({ exportAgentSessions }, { available: true, saveBytes });
    await screen.findByText(/2 条对话/u);
    const exportBtn = screen.getByRole('button', { name: '导出' });

    // Cancelled save dialog must not falsely claim exported.
    fireEvent.click(exportBtn);
    await waitFor(() => expect(saveBytes).toHaveBeenCalledTimes(1));
    expect(document.querySelector('[data-export-result]')).toBeNull();

    // Confirmed save dialog writes bytes and prints the saved path.
    fireEvent.click(exportBtn);
    await waitFor(() => expect(saveBytes).toHaveBeenCalledTimes(2));
    expect(await screen.findByText('D:\\backups\\agent-sessions.json')).toBeTruthy();
  });

  it('disables 立即应用 when retention is 全部保留 and disables 清空对话 when session count is 0', async () => {
    render({
      getAgentWorkspaceSettings: () => Promise.resolve({ ...SETTINGS, session_retention: { mode: 'all' } }),
      getAgentSessionStorage: () => Promise.resolve({
        session_count: 0,
        entry_count: 0,
        conversation_bytes: 0,
        oldest_session_at: null,
        newest_session_at: null,
      }),
    });

    const applyBtn = await screen.findByRole<HTMLButtonElement>('button', { name: '立即应用' });
    const clearBtn = screen.getByRole<HTMLButtonElement>('button', { name: '清空对话' });
    expect(applyBtn.disabled).toBe(true);
    expect(clearBtn.disabled).toBe(true);
  });

  it('supports clearing a stored API key via clear_llm_api_key', async () => {
    const updateConfig = vi.fn().mockResolvedValue({});
    render({
      getConfig: async () => ({ llm: LLM, llm_has_api_key: true }),
      updateConfig,
    });

    fireEvent.click(await screen.findByRole('button', { name: '清除密钥' }));
    const saveBtn = screen.getByRole<HTMLButtonElement>('button', { name: '保存模型设置' });
    expect(saveBtn.disabled).toBe(false);
    fireEvent.click(saveBtn);

    await waitFor(() => expect(updateConfig).toHaveBeenCalledTimes(1));
    expect(updateConfig.mock.calls[0]?.[0]).toMatchObject({ clear_llm_api_key: true });
  });
});

describe('the section shares the settings page shapes', () => {
  it('draws the three blocks as settings blocks with their controls in rows', async () => {
    render();
    await screen.findByLabelText('默认成片时长');

    expect(document.querySelectorAll('[data-settings-block]')).toHaveLength(3);
    expect(document.querySelector('#setting-behavior [data-settings-row]')).not.toBeNull();
    expect(document.querySelector('#setting-conversations [data-settings-row]')).not.toBeNull();
    expect(screen.getByRole('switch', { name: '录制前始终由你确认' }).getAttribute('aria-disabled')).toBe('true');
  });
});
