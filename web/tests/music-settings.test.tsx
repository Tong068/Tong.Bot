import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api, ApiError } from '../src/api';
import { Settings } from '../src/Settings';
import { MusicSettingsPanel, musicUrlError } from '../src/MusicSettings';

const defaults = { musicSignUrl: '', defaultUrl: 'https://api-arksign.9e.nz:442/music_card/card?key=snowluma-wing-tong', revision: 0 };

describe('music card settings', () => {
  it('exposes the service under system settings and persists custom URLs and reset', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'signSettings').mockResolvedValue({ url: '', hasToken: false, configured: false, revision: 0 });
    vi.spyOn(api, 'musicSettings').mockResolvedValue(defaults);
    const save = vi.spyOn(api, 'saveMusicSettings').mockImplementation(async value => ({ ...defaults, ...value, revision: value.revision + 1 }));
    render(<Settings username="operator" onPasswordChanged={vi.fn()} onSignSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '音乐卡片' }));
    const input = await screen.findByLabelText('音卡 API 地址');
    expect(input).toHaveAttribute('placeholder', defaults.defaultUrl);
    const url = 'https://custom.example:442/music_card/card?key=a%2Bb';
    await user.type(input, url); await user.click(screen.getByRole('button', { name: '保存音卡配置' }));
    await waitFor(() => expect(save).toHaveBeenCalledExactlyOnceWith({ musicSignUrl: url, revision: 0 }));
    expect(await screen.findByText('音卡配置已保存并应用，重启后会自动恢复。')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '恢复默认地址' }));
    expect(save).toHaveBeenCalledTimes(1); expect(input).toHaveValue('');
    await user.click(screen.getByRole('button', { name: '保存音卡配置' }));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith({ musicSignUrl: '', revision: 1 }));
  });

  it('validates after interaction and recovers from a revision conflict by reloading', async () => {
    const user = userEvent.setup(); const read = vi.spyOn(api, 'musicSettings').mockResolvedValue(defaults);
    const save = vi.spyOn(api, 'saveMusicSettings').mockRejectedValueOnce(new ApiError(409, 'MUSIC_REVISION_CONFLICT', 'MUSIC_REVISION_CONFLICT'));
    render(<MusicSettingsPanel />);
    const input = await screen.findByLabelText('音卡 API 地址');
    await user.type(input, 'ftp://example.invalid/card');
    expect(input).toHaveAttribute('aria-invalid', 'false');
    await user.tab(); expect(input).toHaveAttribute('aria-invalid', 'true');
    await user.click(screen.getByRole('button', { name: '保存音卡配置' })); expect(save).not.toHaveBeenCalled();
    await user.clear(input); await user.type(input, defaults.defaultUrl);
    await user.click(screen.getByRole('button', { name: '保存音卡配置' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('重新读取');
    expect(input).toHaveValue(defaults.defaultUrl);
    read.mockResolvedValue({ ...defaults, musicSignUrl: 'https://new.example/card?key=value', revision: 4 });
    await user.click(screen.getByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(input).toHaveValue('https://new.example/card?key=value'));
    save.mockResolvedValue({ ...defaults, revision: 5 });
    await user.click(screen.getByRole('button', { name: '恢复默认地址' }));
    await user.click(screen.getByRole('button', { name: '保存音卡配置' }));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith({ musicSignUrl: '', revision: 4 }));
  });

  it('accepts paths and API query keys while rejecting unsupported endpoints', () => {
    for (const url of ['', defaults.defaultUrl, 'http://127.0.0.1:1234/card?key=local']) expect(musicUrlError(url)).toBe('');
    for (const url of ['ftp://example.invalid', 'https://user@example.invalid', 'https://example.invalid/#hash', 'https://example.invalid/a\nb']) expect(musicUrlError(url)).not.toBe('');
  });
});
