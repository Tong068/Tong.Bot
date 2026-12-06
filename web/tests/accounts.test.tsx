import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Accounts } from '../src/Accounts';
import { api, ApiError } from '../src/api';
import type { InstanceStatus } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '测试实例', profile: 'linux', device: { name: 'Linux', model: 'Linux', guidHex: '', androidId: '', qimei: '', signDeviceId: '', bound: false }, uin: 0, nickname: '', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: false };
afterEach(() => vi.useRealTimers());
function imageUrls() {
  const create = vi.fn().mockReturnValue('blob:qr-image'); const revoke = vi.fn();
  vi.stubGlobal('URL', Object.assign(class extends URL {}, { createObjectURL: create, revokeObjectURL: revoke }));
  return { create, revoke };
}

describe('account login and deletion', () => {
  it('fetches a newly ready QR immediately and ignores the superseded request', async () => {
    vi.useFakeTimers(); const urls = imageUrls();
    let finish!: (blob: Blob | null) => void;
    const qr = vi.spyOn(api, 'qr').mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
      .mockResolvedValue(new Blob(['ready'], { type: 'image/png' }));
    const refresh = vi.fn();
    const { rerender } = render(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(qr).toHaveBeenCalledOnce();
    rerender(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    await act(async () => {});
    expect(qr).toHaveBeenCalledTimes(2); expect(qr.mock.calls[0][1]?.aborted).toBe(true);
    expect(screen.getByRole('img')).toHaveAttribute('src', 'blob:qr-image');
    await act(async () => finish(null));
    expect(screen.getByRole('img')).toBeInTheDocument(); expect(urls.create).toHaveBeenCalledOnce();
  });
  it('shows QR while an unrelated post-start refresh is still pending', async () => {
    imageUrls(); vi.spyOn(api, 'command').mockResolvedValue(undefined);
    vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['ready'], { type: 'image/png' }));
    let finish!: () => void;
    const refresh = vi.fn(() => new Promise<void>(resolve => { finish = resolve; }));
    const { rerender } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '启动 / 登录' }));
    await act(async () => {});
    rerender(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument();
    expect(screen.queryByText('正在启动账号')).not.toBeInTheDocument();
    await act(async () => finish());
  });
  it('waits for startup then polls until a PNG is ready and releases it on close', async () => {
    vi.useFakeTimers(); const urls = imageUrls();
    let started!: () => void;
    const command = vi.spyOn(api, 'command').mockImplementation(() => new Promise(resolve => { started = resolve; }));
    const qr = vi.spyOn(api, 'qr').mockResolvedValueOnce(null).mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender, unmount } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '启动 / 登录' }));
    expect(screen.getByText('正在启动账号')).toBeInTheDocument(); expect(qr).not.toHaveBeenCalled();
    await act(async () => started());
    expect(qr).not.toHaveBeenCalled();
    rerender(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    await act(async () => {});
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'start'); expect(qr).toHaveBeenCalledOnce();
    expect(screen.getByText('正在等待二维码，生成后会自动显示。')).toBeInTheDocument(); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2000));
    expect(screen.getByRole('img', { name: '测试实例 的 QQ 登录二维码' })).toHaveAttribute('src', 'blob:qr-image');
    expect(urls.create).toHaveBeenCalledOnce();
    unmount(); expect(qr.mock.calls[1][1]?.aborted).toBe(true); expect(urls.revoke).toHaveBeenCalledWith('blob:qr-image');
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledTimes(2);
  });
  it('shows the actual login failure and lets the user restart from the dialog', async () => {
    const user = userEvent.setup(); imageUrls();
    const command = vi.spyOn(api, 'command').mockRejectedValueOnce(new ApiError(422, 'CONNECTION_NOT_CONFIGURED', 'CONNECTION_NOT_CONFIGURED')).mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '启动 / 登录' }));
    expect(within(screen.getByRole('dialog')).getByRole('alert')).toHaveTextContent('请先在系统设置中配置签名服务');
    expect(qr).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '重新获取二维码' }));
    rerender(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument(); expect(command).toHaveBeenCalledTimes(2);
  });
  it.each(['restoring', 'authenticating', 'connecting', 'registering', 'registered-awaiting-heartbeat', 'online-verified'])('does not request QR images in %s', async state => {
    vi.useFakeTimers(); const qr = vi.spyOn(api, 'qr'); const command = vi.spyOn(api, 'command'); const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, state, connected: true, hasTickets: true, online: state === 'online-verified' }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(() => vi.advanceTimersByTimeAsync(10000));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '刷新' }));
    await act(() => vi.advanceTimersByTimeAsync(10000));
    expect(qr).not.toHaveBeenCalled(); expect(command).not.toHaveBeenCalled();
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    expect(screen.getByRole('dialog')).not.toHaveTextContent('使用手机 QQ 扫描');
  });
  it('cancels QR polling after scan confirmation and keeps it stopped after login and reopening', async () => {
    vi.useFakeTimers(); const urls = imageUrls(); const refresh = vi.fn().mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const { rerender } = render(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(screen.getByRole('img')).toBeInTheDocument();
    rerender(<Accounts instances={[{ ...instance, state: 'authenticating', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.getByRole('dialog')).toHaveTextContent('无需再次扫码');
    expect(qr.mock.calls[0][1]?.aborted).toBe(true); expect(urls.revoke).toHaveBeenCalledWith('blob:qr-image');
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledOnce();
    rerender(<Accounts instances={[{ ...instance, state: 'online-verified', connected: true, online: true, hasTickets: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.getByRole('heading', { name: 'QQ 已登录' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '完成' })); fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledOnce();
  });
  it('stops polling terminal failures and removes stale QR images', async () => {
    vi.useFakeTimers(); imageUrls();
    const qr = vi.spyOn(api, 'qr').mockResolvedValueOnce(new Blob(['png'], { type: 'image/png' }))
      .mockRejectedValue(new ApiError(409, 'QR_EXPIRED', 'QR_EXPIRED'));
    render(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(screen.getByRole('img')).toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2000));
    expect(screen.getByRole('alert')).toHaveTextContent('二维码已过期'); expect(screen.queryByRole('img')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledTimes(2);
  });
  it.each([['SIGNING_UNAUTHORIZED', '签名服务拒绝认证'], ['SIGNING_DEVICE_BUSY', '旧 Bot 实例']])('displays asynchronous %s failures reported by account status', async (error, message) => {
    const user = userEvent.setup(); const qr = vi.spyOn(api, 'qr');
    render(<Accounts instances={[{ ...instance, error }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '二维码' }));
    expect(within(screen.getByRole('dialog')).getByRole('alert')).toHaveTextContent(message); expect(qr).not.toHaveBeenCalled();
  });
  it('requires confirmation, deletes suspended instances too, and refreshes the list', async () => {
    const user = userEvent.setup(); const remove = vi.spyOn(api, 'deleteInstance').mockResolvedValue(undefined);
    const command = vi.spyOn(api, 'command'); const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, transferSuspended: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.queryByRole('button', { name: '退出 QQ' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '删除' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('关联 OneBot 连接'); expect(screen.getByRole('button', { name: '取消' })).toHaveFocus(); expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '取消' })); expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '删除' }));
    await user.click(screen.getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(refresh).toHaveBeenCalledOnce()); expect(remove).toHaveBeenCalledExactlyOnceWith('one'); expect(command).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getByRole('status')).toHaveTextContent('已删除');
  });
  it('keeps the deletion dialog and account when removal fails', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'deleteInstance').mockRejectedValue(new Error('SESSION_STORE_BUSY'));
    const refresh = vi.fn(); render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '删除' })); await user.click(screen.getByRole('button', { name: '确认删除' }));
    expect(screen.getByRole('dialog')).toBeInTheDocument(); expect(screen.getByRole('alert')).toHaveTextContent('实例数据正被其他进程使用'); expect(refresh).not.toHaveBeenCalled();
  });
});
