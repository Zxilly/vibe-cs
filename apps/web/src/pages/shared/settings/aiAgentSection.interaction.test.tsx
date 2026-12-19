import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { LlmConfig } from '../../../shared/desktop/dto';
import { renderPage } from '../../../test/renderPage';
import { AiAgentSection } from './AiAgentSection';

function render(overrides: Record<string, unknown> = {}) {
  renderPage({
    element: <AiAgentSection />,
    client: {
      getConfig: () => new Promise(() => {}),
      listAgentSessions: () => Promise.resolve({ items: [], total: 2, page: 1, page_size: 1 }),
      ...overrides,
    },
  });
}

const LLM: LlmConfig = {
  provider: 'openai',
  model: 'test-model',
  base_url: 'https://example.com/v1',
  api_key: '',
  prompt: '',
  parameter_style: 'openai',
  parameters: {},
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
      ok: true,
      provider: 'openai',
      model: 'test-model',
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

describe('conversation clearing and API key clearing', () => {
  it('disables 清空对话 when session count is 0 and clears conversations after confirmation', async () => {
    const clearAgentSessions = vi.fn().mockResolvedValue({ removed_sessions: 2 });
    render({ clearAgentSessions });

    await screen.findByText(/当前共 2 条对话/u);
    const clearBtn = screen.getByRole<HTMLButtonElement>('button', { name: '清空对话' });
    expect(clearBtn.disabled).toBe(false);
    fireEvent.click(clearBtn);

    fireEvent.click(await screen.findByRole('button', { name: '确认清空' }));
    await waitFor(() => expect(clearAgentSessions).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/已删除 2 条对话/u)).toBeTruthy();
  });

  it('disables 清空对话 when there are zero conversations', async () => {
    render({
      listAgentSessions: () => Promise.resolve({ items: [], total: 0, page: 1, page_size: 1 }),
    });

    await screen.findByText(/当前共 0 条对话/u);
    const clearBtn = screen.getByRole<HTMLButtonElement>('button', { name: '清空对话' });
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
