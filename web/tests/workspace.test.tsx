import { StrictMode, useState } from 'react';
import { act, render, renderHook, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useResource } from '../src/workspaceData';
import { Overview, overviewCounts } from '../src/Overview';
import { readRoute, pageLink } from '../src/navigation';
import { Connections } from '../src/Connections';
import { Accounts } from '../src/Accounts';
import { Modal } from '../src/ui';
import { api } from '../src/api';
import { connectionDefaults } from '../src/connectionModel';
import type { ConnectionView, InstanceStatus } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '测试账号', profile: 'linux', device: { name: 'Linux', model: 'Linux', guidHex: '', androidId: '', qimei: '', signDeviceId: '', bound: false }, uin: 1234, nickname: '测试', state: 'online', connected: true, online: true, tokenReady: true, signHealthy: true, error: null, hasTickets: true };
const connection: ConnectionView = { ...connectionDefaults('http_api', 'one'), id: 'c', name: '入口', enabled: true, hasAccessToken: true, hasHttpSecret: false, revision: 1, status: { id: 'c', instanceId: 'one', transport: 'http_api', state: 'listening' } };
const live = { epoch: 0, events: [], logs: [], status: 'live' as const, gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '', reloadLogs: vi.fn() };
afterEach(() => { vi.useRealTimers(); window.location.hash = ''; });

describe('workspace resource ownership', () => {
  it('coalesces account notifications during a read and never installs the stale snapshot', async () => {
    vi.useFakeTimers();
    let finish!: (value: string[]) => void;
    const load = vi.fn<() => Promise<string[]>>()
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
      .mockResolvedValue(['online']);
    const { result } = renderHook(() => useResource(load));
    await act(async () => {});
    act(() => { void result.current.refresh(true); void result.current.refresh(true); });
    expect(load).toHaveBeenCalledOnce();
    await act(async () => finish(['connecting']));
    expect(load).toHaveBeenCalledTimes(2);
    expect(result.current.data).toEqual(['online']);
    expect(result.current.loading).toBe(false);
  });
  it('does not run a queued account refresh after unmount', async () => {
    let finish!: (value: string[]) => void;
    const load = vi.fn(() => new Promise<string[]>(resolve => { finish = resolve; }));
    const { result, unmount } = renderHook(() => useResource(load));
    await act(async () => {});
    act(() => { void result.current.refresh(true); });
    unmount();
    await act(async () => finish(['old']));
    expect(load).toHaveBeenCalledOnce();
  });
  it('reads static configuration once, then only on explicit refresh', async () => {
    vi.useFakeTimers(); const load = vi.fn().mockResolvedValue(['settings']);
    const { result } = renderHook(() => useResource(load, true, 0));
    await act(() => vi.advanceTimersByTimeAsync(60000));
    await act(async () => document.dispatchEvent(new Event('visibilitychange')));
    expect(load).toHaveBeenCalledOnce();
    await act(() => result.current.refresh()); expect(load).toHaveBeenCalledTimes(2);
  });
  it('deduplicates concurrent reads and discards an older response after a mutation', async () => {
    let resolve!: (value: string[]) => void;
    const load = vi.fn(() => new Promise<string[]>(done => { resolve = done; }));
    const { result } = renderHook(() => useResource(load));
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    act(() => { void result.current.refresh(); void result.current.refresh(); });
    expect(load).toHaveBeenCalledOnce();
    act(() => result.current.replace(() => ['saved']));
    await act(async () => { resolve(['stale']); });
    expect(result.current.data).toEqual(['saved']);
  });
  it('keeps the last successful snapshot when a later read fails', async () => {
    const load = vi.fn<() => Promise<string[]>>().mockResolvedValueOnce(['known']).mockRejectedValueOnce(new Error('offline'));
    const { result } = renderHook(() => useResource(load));
    await waitFor(() => expect(result.current.data).toEqual(['known']));
    await act(() => result.current.refresh());
    expect(result.current.data).toEqual(['known']); expect(result.current.error).toBe('offline');
  });
  it('does not poll hidden pages, and refreshes on becoming visible', async () => {
    vi.useFakeTimers();
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    const load = vi.fn().mockResolvedValue([]);
    const { unmount } = renderHook(() => useResource(load));
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(load).not.toHaveBeenCalled();
    visibility.mockReturnValue('visible');
    await act(async () => document.dispatchEvent(new Event('visibilitychange')));
    expect(load).toHaveBeenCalledOnce();
    unmount(); await act(() => vi.advanceTimersByTimeAsync(10000)); expect(load).toHaveBeenCalledOnce();
  });
  it('survives StrictMode effect replay without accepting the abandoned request', async () => {
    const load = vi.fn().mockResolvedValue(['ready']);
    const { result } = renderHook(() => useResource(load), { wrapper: StrictMode });
    await waitFor(() => expect(result.current.data).toEqual(['ready']));
    expect(result.current.loading).toBe(false);
  });
});

describe('overview and contextual navigation', () => {
  it('does not present a failed initial account load as an empty account list', () => {
    render(<Accounts instances={[]} nodes={[]} loading={false} unavailable refresh={vi.fn()} />);
    expect(screen.getByText('账号数据暂不可用')).toBeInTheDocument();
    expect(screen.queryByText('创建你的第一个实例')).not.toBeInTheDocument();
    expect(screen.getByText('在线 — / — · 管理登录与设备')).toBeInTheDocument();
  });
  it('returns focus to the trigger when a dialog is unmounted by its cancel action', async () => {
    function Example() {
      const [open, setOpen] = useState(false);
      return <><button onClick={() => setOpen(true)}>打开</button>{open && <Modal title="确认" onClose={() => setOpen(false)}><button autoFocus onClick={() => setOpen(false)}>取消</button></Modal>}</>;
    }
    const user = userEvent.setup();
    render(<StrictMode><Example /></StrictMode>);
    const trigger = screen.getByRole('button', { name: '打开' });
    await user.click(trigger);
    expect(screen.getByRole('button', { name: '取消' })).toHaveFocus();
    await user.click(screen.getByRole('button', { name: '取消' }));
    await waitFor(() => expect(trigger).toHaveFocus());
  });
  it('distinguishes unavailable data, enabled nodes and actual availability', () => {
    expect(overviewCounts(null, null)).toEqual({ online: undefined, enabled: undefined, available: undefined });
    expect(overviewCounts([instance], [connection, { ...connection, id: 'bad', status: { state: 'error' } }, { ...connection, id: 'off', enabled: false }])).toEqual({ online: 1, enabled: 2, available: 1 });
  });
  it('counts a partially connected global connection as available in the overview', () => {
    const partial: ConnectionView = {
      ...connectionDefaults('reverse_ws', '*'), id: 'global', name: '全局入口', enabled: true,
      hasAccessToken: false, hasHttpSecret: false, revision: 1,
      status: { id: 'global', instanceId: '*', transport: 'reverse_ws', state: 'partial', connected: true, healthy: false, accountCount: 2, onlineCount: 2, connectedCount: 1 },
    };
    expect(overviewCounts([instance], [partial])).toEqual({ online: 1, enabled: 1, available: 1 });
    render(<Overview instances={[instance]} connections={[partial]} sign={null} signError="" live={live} />);
    const available = screen.getByRole('link', { name: /可用连接/ });
    expect(available.querySelector('strong')).toHaveTextContent('1');
    expect(screen.getByText('部分连接')).toBeInTheDocument();
    const link = screen.getByRole('link', { name: /全局入口/ });
    expect(link).toHaveTextContent('部分连接');
    expect(link.querySelector('.badge')).toHaveClass('good');
  });
  it('shows real summaries and links each account to the corresponding filtered page', () => {
    render(<Overview instances={[instance]} connections={[connection]} sign={null} signError="" live={live} />);
    expect(screen.getByRole('link', { name: /测试账号/ })).toHaveAttribute('href', '#accounts?account=one');
    expect(screen.getByRole('link', { name: /入口/ })).toHaveAttribute('href', '#nodes?account=one');
    expect(screen.getByText('监听中 · 可用')).toBeInTheDocument();
    expect(screen.queryByText('客户端已连接')).not.toBeInTheDocument();
  });
  it('defaults to overview and retains the legacy page alias without losing account context', () => {
    expect(readRoute().page).toBe('overview');
    window.location.hash = '#connections?account=one';
    expect(readRoute()).toEqual({ page: 'nodes', account: 'one' });
    expect(pageLink('logs', 'a&b')).toBe('#logs?account=a%26b');
  });
  it('uses the shared resource without a second fetch and filters by account and state', async () => {
    const list = vi.spyOn(api, 'connections');
    const user = userEvent.setup();
    render(<Connections instances={[instance]} initialAccount="one" resource={{ data: [connection, { ...connection, id: 'other', name: '其他账号入口', instanceId: 'two' }], error: '', loading: false, refresh: vi.fn(), replace: vi.fn(), suspend: () => () => {} }} />);
    expect(screen.getByRole('heading', { name: '入口' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: '其他账号入口' })).not.toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText('连接状态'), 'disabled');
    expect(screen.queryByRole('heading', { name: '入口' })).not.toBeInTheDocument();
    expect(list).not.toHaveBeenCalled();
  });
});
