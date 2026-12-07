/*
 * Interaction tests for the settings sections — read failures, 应用 and 文件与资料库.
 * (游戏与录制 and 高级与诊断 live in `gameAndAdvancedSections.interaction.test.tsx`;
 * 「AI 与 Agent」 has its own file from 3e.)
 *
 * What these pin is the part that is easy to get wrong and invisible when it
 * is: **a settings write sends the whole config document.** `updateConfig`
 * replaces it, so a section that built a partial object would silently reset
 * every field it did not know about — including the ones another section owns.
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AppConfig } from '../../../shared/desktop/dto';
import { AppSection } from './AppSection';
import { FilesSection } from './FilesSection';
import { GameSection } from './GameSection';
import { CONFIG, STORAGE, loaded, renderSettingsSection as render } from './test/settingsHarness';

describe('settings read failures', () => {
  it.each([
    ['app', AppSection],
    ['files', FilesSection],
    ['game', GameSection],
  ] as const)('%s offers a retry even when the failure has no displayable message', async (_name, Section) => {
    const getConfig = vi.fn()
      .mockRejectedValueOnce(new TypeError('Cannot read properties of undefined'))
      .mockResolvedValue(CONFIG);
    render(<Section />, { getConfig });

    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('无法读取设置');
    expect(alert.textContent).not.toContain('undefined');
    fireEvent.click(screen.getByRole('button', { name: '重试' }));

    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    expect(getConfig).toHaveBeenCalledTimes(2);
  });

  it('does not describe a failed encoder check as an empty result', async () => {
    const quickCheck = vi.fn().mockRejectedValue(new Error('encoder probe failed'));
    render(<GameSection />, { quickCheck });

    expect((await screen.findByRole('alert')).textContent).toContain('无法检查视频编码器');
    expect(screen.queryByText('这次检查里没有编码器项。完整的检查列表在「高级与诊断」。')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    await waitFor(() => expect(quickCheck).toHaveBeenCalledTimes(2));
  });
});

describe('应用', () => {
  it('writes the whole document when the theme changes', async () => {
    const { written } = render(<AppSection />);
    await loaded('语言');

    fireEvent.click(screen.getByRole('radio', { name: '深色' }));

    await waitFor(() => expect(written).toHaveLength(1));
    // Everything else intact — `updateConfig` replaces the document.
    expect(written[0]).toEqual({ ...CONFIG, theme: 'dark' });
  });

  it('says the change applies at the next start rather than pretending it is live', async () => {
    render(<AppSection />);
    await loaded('语言');
    expect(document.body.textContent).toContain('下次启动应用时生效');
  });

  it('groups the current controls into two bounded settings panels', async () => {
    render(<AppSection />);
    await loaded('语言');

    expect(document.querySelectorAll('[data-settings-block]')).toHaveLength(2);
    expect(document.querySelectorAll('[data-settings-row]')).toHaveLength(3);
  });

  it('refuses a non-HTTPS update source at the field, not at the service', async () => {
    const { written } = render(<AppSection />);
    await loaded('更新源');

    const input = screen.getByLabelText('更新源地址');
    fireEvent.change(input, { target: { value: 'http://example.com/manifest.json' } });
    fireEvent.blur(input);

    expect(document.body.textContent).toContain('只接受 https://');
    expect(written).toHaveLength(0);
  });

  it('accepts an HTTPS one', async () => {
    const { written } = render(<AppSection />);
    await loaded('更新源');

    const input = screen.getByLabelText('更新源地址');
    fireEvent.change(input, { target: { value: 'https://example.com/manifest.json' } });
    fireEvent.blur(input);

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]?.update_manifest_url).toBe('https://example.com/manifest.json');
  });

  it('preserves a failed update-source draft and retries the same value with Enter', async () => {
    const updateConfig = vi.fn()
      .mockRejectedValueOnce(new Error('disk is full'))
      .mockImplementation((config: AppConfig) => Promise.resolve(config));
    render(<AppSection />, { updateConfig });
    const input = await screen.findByLabelText<HTMLInputElement>('更新源地址');
    fireEvent.change(input, { target: { value: 'https://example.com/manifest.json' } });
    fireEvent.blur(input);

    expect((await screen.findByRole('alert')).textContent).toContain('设置未能保存');
    expect(input.value).toBe('https://example.com/manifest.json');
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(updateConfig).toHaveBeenCalledTimes(2));
    expect(updateConfig.mock.calls[1]?.[0]).toEqual({ ...CONFIG, update_manifest_url: 'https://example.com/manifest.json' });
    expect((await screen.findByRole('status')).textContent).toContain('设置已保存');
  });

  it('rejects incomplete HTTPS URLs and associates the explanation with the field', async () => {
    const { written } = render(<AppSection />);
    const input = await screen.findByLabelText('更新源地址');
    fireEvent.change(input, { target: { value: 'https://' } });
    fireEvent.blur(input);
    expect(written).toHaveLength(0);
    expect(input.getAttribute('aria-describedby')).toBe('update-manifest-error');
    expect(screen.getByRole('alert').textContent).toContain('完整地址');
  });
});

describe('文件与资料库', () => {
  it('prints usage and free space from the storage read', async () => {
    render(<FilesSection />);
    await waitFor(() => {
      expect(document.querySelector('[data-storage-usage]')).not.toBeNull();
    });
    expect(document.querySelector('[data-storage-usage]')?.textContent).toContain('GB');
  });

  it('says the scan was partial rather than printing a total that is too small', async () => {
    render(<FilesSection />, {
      storageStatus: () => Promise.resolve({ ...STORAGE, scan_complete: false }),
    });
    await waitFor(() => {
      expect(document.body.textContent).toContain('只统计了一部分');
    });
  });

  it('removes a watched folder and keeps the rest of the config', async () => {
    const { written } = render(<FilesSection />);
    await waitFor(() => {
      expect(document.querySelector('[data-watch-path]')).not.toBeNull();
    });

    fireEvent.click(screen.getByRole('button', { name: '移除' }));

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]).toEqual({ ...CONFIG, demo_watch_paths: [] });
  });

  it('warns that changing the data directory leaves the old files behind', async () => {
    // The picker needs a desktop shell, which the harness does not provide —
    // so what is asserted is that the row states the consequence, which is the
    // part a user has to read before they press anything.
    render(<FilesSection />);
    await loaded('位置');
    expect(document.body.textContent).toContain('已有文件保留在原位置');
  });

  it('saves the complete Steam history connection without resetting other settings', async () => {
    const { written } = render(<FilesSection />);
    const steamId = await screen.findByLabelText(/^Steam ID/u);

    fireEvent.change(steamId, { target: { value: '76561198000000000' } });
    fireEvent.change(screen.getByLabelText(/^Steam Web API 密钥/u), { target: { value: 'a'.repeat(32) } });
    fireEvent.change(screen.getByLabelText(/^Steam 验证码/u), { target: { value: 'ABCD-EFGHI-JKLM' } });
    fireEvent.change(screen.getByLabelText(/^最近分享代码/u), {
      target: { value: 'CSGO-ABCDE-ABCDE-ABCDE-ABCDE-ABCDE' },
    });
    fireEvent.click(screen.getByRole('button', { name: '保存 Steam 设置' }));

    await waitFor(() => expect(written).toHaveLength(1));
    expect(written[0]?.steam.steam_id).toBe('76561198000000000');
    expect(written[0]?.steam.web_api_key).toBe('a'.repeat(32));
    expect(written[0]?.data_dir).toBe(CONFIG.data_dir);
    expect(written[0]?.llm).toEqual(CONFIG.llm);
  });

  it.each(['Steam Web API 密钥', 'Steam 验证码', '最近分享代码'])('validates replacement %s even when a value is stored', async (label) => {
    const stored = {
      ...CONFIG,
      steam: { ...CONFIG.steam, steam_id: '76561198000000000' },
      steam_has_web_api_key: true,
      steam_has_authentication_code: true,
      steam_has_share_code: true,
    };
    const { written } = render(<FilesSection />, { getConfig: async () => stored });
    const field = await screen.findByLabelText(label);
    expect(field.hasAttribute('aria-required')).toBe(false);
    // Clean form keeps save disabled until an edit is made.
    expect(screen.getByRole('button', { name: '保存 Steam 设置' }).hasAttribute('disabled')).toBe(true);

    fireEvent.change(field, { target: { value: 'bad replacement' } });

    const save = screen.getByRole('button', { name: '保存 Steam 设置' });
    expect(save.hasAttribute('disabled')).toBe(true);
    expect(field.getAttribute('aria-invalid')).toBe('true');
    fireEvent.click(save);
    expect(written).toHaveLength(0);
    // Editing another valid field with the replacement cleared enables saving.
    fireEvent.change(field, { target: { value: '' } });
    fireEvent.change(screen.getByLabelText(/^Steam ID/u), { target: { value: '76561198000000001' } });
    expect(screen.getByRole('button', { name: '保存 Steam 设置' }).hasAttribute('disabled')).toBe(false);
  });
});
