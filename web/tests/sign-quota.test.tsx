import { act, render, renderHook, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api, type SavedSignQuota, type SignQuota } from '../src/api';
import { Settings, SignForm } from '../src/Settings';
import { useSignQuota } from '../src/signQuota';

const saved = { url: 'http://127.0.0.1:8081', hasToken: true, configured: true, revision: 1 };
const personal = { kind: 'personal', quota: 3, used: 1, remaining: 2, any_account: false } as const;
const shared = { kind: 'shared', quota: null, used: null, remaining: null, any_account: true } as const;
const healthy = { healthy: true, profile: 'linux', profiles: [] };
const summary = '个人 Key：已用 1 / 总额度 3，剩余 2';
const passed = '连接测试通过，当前签名服务可用。';

describe('signing quota', () => {
  it('shares a recent read across pages and fetches again on a later visit', async () => {
    const load = vi.spyOn(api, 'signQuota').mockResolvedValueOnce({ configured: true, quota: personal })
      .mockResolvedValueOnce({ configured: true, quota: shared });
    const now = Date.now();
    const clock = vi.spyOn(Date, 'now').mockReturnValue(now);
    const { result } = renderHook(useSignQuota);
    act(() => result.current.load());
    await waitFor(() => expect(result.current.data?.quota).toEqual(personal));
    act(() => result.current.load());
    expect(load).toHaveBeenCalledOnce();
    clock.mockReturnValue(now + 60_000);
    act(() => result.current.load());
    await waitFor(() => expect(result.current.data?.quota).toEqual(shared));
    expect(load).toHaveBeenCalledTimes(2);
  });

  it('requests only the admin quota endpoint, without a browser-side bearer or request body', async () => {
    const fetch = vi.fn().mockResolvedValue(Response.json({ configured: true, quota: personal }));
    vi.stubGlobal('fetch', fetch);
    expect(await api.signQuota()).toEqual({ configured: true, quota: personal });
    expect(fetch).toHaveBeenCalledExactlyOnceWith('/admin/api/settings/sign/quota', expect.objectContaining({
      method: 'GET', credentials: 'same-origin', cache: 'no-store',
    }));
    const request = fetch.mock.calls[0][1];
    expect(request.headers.has('authorization')).toBe(false);
    expect(request.body).toBeUndefined();
  });

  it.each<[SignQuota, string]>([
    [personal, summary],
    [{ ...personal, quota: 0, used: 0, remaining: 0 }, '个人 Key：当前额度为 0，请先在 Tong.sign 用户页面申请额度'],
    [{ ...personal, used: 3, remaining: 0 }, '个人 Key：已用 3 / 总额度 3，剩余 0'],
    [{ ...personal, any_account: true, remaining: null }, '个人 Key：任意账号权限已开启（不限额）'],
    [shared, '共享令牌：不限额'],
  ])('announces the saved quota as %s', async (quota, text) => {
    vi.spyOn(api, 'signSettings').mockResolvedValue(saved);
    const load = vi.spyOn(api, 'signQuota').mockResolvedValue({ configured: true, quota });
    render(<Settings username="operator" onPasswordChanged={vi.fn()} onSignSaved={vi.fn()} />);
    expect(await screen.findByText(text)).toHaveAttribute('role', 'status');
    expect(load).toHaveBeenCalledOnce();
    expect(screen.getByLabelText('签名 API 密钥')).toHaveValue('');
  });

  it('reads the saved quota after initial configuration and a replacement, without echoing either key', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'signSettings').mockResolvedValue({ configured: false, url: '', hasToken: false, revision: 0 });
    const load = vi.spyOn(api, 'signQuota').mockResolvedValueOnce({ configured: true, quota: personal })
      .mockResolvedValueOnce({ configured: true, quota: shared });
    vi.spyOn(api, 'saveSignSettings').mockResolvedValueOnce(saved).mockResolvedValueOnce({ ...saved, revision: 2 });
    render(<Settings username="operator" onPasswordChanged={vi.fn()} onSignSaved={vi.fn()} />);
    expect(await screen.findByText('尚未配置签名服务')).toBeInTheDocument();
    expect(load).not.toHaveBeenCalled();
    await user.type(screen.getByLabelText('签名 API 地址'), saved.url);
    for (const [key, text] of [['fixture-first', summary], ['fixture-second', '共享令牌：不限额']]) {
      await user.type(screen.getByLabelText('签名 API 密钥'), key);
      await user.click(screen.getByRole('button', { name: '保存签名配置' }));
      expect(await screen.findByText(text)).toBeInTheDocument();
      expect(screen.getByLabelText('签名 API 密钥')).toHaveValue('');
      expect(document.body).not.toHaveTextContent(key);
    }
    expect(load).toHaveBeenCalledTimes(2);
  });

  it('keeps a successful test and its quota when an older saved read resolves late', async () => {
    const user = userEvent.setup();
    let complete!: (value: SavedSignQuota) => void;
    const load = vi.spyOn(api, 'signQuota').mockImplementation(() => new Promise(done => { complete = done; }));
    vi.spyOn(api, 'testSignSettings').mockResolvedValue({ ...healthy, quota: personal });
    render(<SignForm value={saved} onSaved={vi.fn()} />);
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    await user.click(screen.getByRole('button', { name: '测试连接' }));
    await act(async () => complete({ configured: true, quota: shared }));
    expect(screen.getByText(passed)).toBeInTheDocument();
    expect(screen.getByText(summary)).toBeInTheDocument();
    expect(screen.queryByText('共享令牌：不限额')).not.toBeInTheDocument();
    expect(load).toHaveBeenCalledOnce();
  });

  it('limits candidate results to the unchanged draft and restores the saved quota on revert', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'signQuota').mockResolvedValue({ configured: true, quota: personal });
    vi.spyOn(api, 'testSignSettings').mockResolvedValue({ ...healthy, quota: shared });
    render(<SignForm value={saved} onSaved={vi.fn()} />);
    expect(await screen.findByText(summary)).toBeInTheDocument();
    const field = screen.getByLabelText('签名 API 密钥');
    await user.type(field, 'fixture-draft');
    expect(screen.queryByText(summary)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '刷新额度' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '测试连接' }));
    expect(await screen.findByText('共享令牌：不限额')).toBeInTheDocument();
    expect(screen.getByText(passed)).toBeInTheDocument();
    await user.clear(field);
    expect(screen.getByText(summary)).toBeInTheDocument();
    expect(screen.queryByText(passed)).not.toBeInTheDocument();
  });

  it.each([
    ['QUOTA_ENDPOINT_UNAVAILABLE', '当前 Tong.sign 未提供额度查询接口，请升级服务端'],
    ['QUOTA_NETWORK_ERROR', '额度读取失败：无法连接 Tong.sign，请检查服务地址和网络'],
    ['QUOTA_UNAUTHORIZED', '额度读取失败：签名服务拒绝认证，请检查密钥是否有效'],
    ['QUOTA_TIMEOUT', '额度读取失败：请求超时，请检查网络后重试'],
  ])('keeps health visible on %s and refreshes independently', async (quotaError, message) => {
    const user = userEvent.setup();
    const load = vi.spyOn(api, 'signQuota').mockResolvedValue({ configured: true, quota: personal });
    const test = vi.spyOn(api, 'testSignSettings').mockResolvedValue({ ...healthy, quota: null, quotaError });
    render(<SignForm value={saved} onSaved={vi.fn()} />);
    await screen.findByText(summary);
    await user.click(screen.getByRole('button', { name: '测试连接' }));
    expect(await screen.findByText(message)).toHaveAttribute('role', 'status');
    expect(screen.getByText(passed)).toBeInTheDocument();
    expect(screen.queryByText(summary)).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '刷新额度' }));
    expect(await screen.findByText(summary)).toBeInTheDocument();
    expect(screen.getByText(passed)).toBeInTheDocument();
    expect(test).toHaveBeenCalledOnce();
    expect(load).toHaveBeenCalledTimes(2);
  });

  it('reports a failed browser request without rendering the raw error', async () => {
    vi.spyOn(api, 'signQuota').mockRejectedValue(new TypeError('fixture-private'));
    render(<SignForm value={saved} onSaved={vi.fn()} />);
    expect(await screen.findByText(/额度读取失败：网络连接失败/)).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent('fixture-private');
  });
});
