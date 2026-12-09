import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Events, Logs, type LiveData } from '../src/LogViewer';
import { connectionNodes, instanceOneBotStatus, nodeAvailable } from '../src/nodeStatus';
import { LiveStore } from '../src/stream';
import type { DiagnosticEvent, QqLog } from '../src/types';

function event(sequence: number, kind = 'onebot'): DiagnosticEvent {
  return { sequence, time: '2026-12-04T12:00:00Z', kind, instanceId: 'one', data: { marker: `record-${sequence}` } };
}
function view(events: DiagnosticEvent[], epoch = 0): LiveData {
  return { epoch, events, logs: [], status: 'live', gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '', reloadLogs: vi.fn() };
}

describe('local event view cutoff', () => {
  it('clears displayed history without changing shared data or calling the server, then shows new events', async () => {
    const user = userEvent.setup(); const fetcher = vi.fn(); vi.stubGlobal('fetch', fetcher);
    const store = new LiveStore(); store.accept(event(1)); store.accept(event(2)); store.flush();
    const live = () => ({ ...store.snapshot(), reloadLogs: vi.fn() });
    const { rerender } = render(<Events live={live()} instances={[]} />);
    expect(screen.getByRole('button', { name: /record-1"/ })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '清空视图' }));
    expect(screen.queryByRole('button', { name: /record-\d+"/ })).not.toBeInTheDocument();
    expect(store.snapshot().events.map(item => item.sequence)).toEqual([1, 2]);
    expect(fetcher).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '导出事件' })).toBeDisabled();
    store.accept(event(3)); store.flush(); rerender(<Events live={live()} instances={[]} />);
    expect(screen.getByRole('button', { name: /record-3"/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /record-1"/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /record-2"/ })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '导出事件' })).toBeEnabled(); store.stop();
  });
  it('preserves filters and clears through the latest received cursor while paused', async () => {
    const user = userEvent.setup(); const initial = [event(1), event(2, 'api_call')];
    const { rerender } = render(<Events live={view(initial)} instances={[]} />);
    await user.selectOptions(screen.getByLabelText('事件类型'), 'onebot');
    await user.click(screen.getByRole('button', { name: '暂停显示' }));
    const received = [...initial, event(3)]; rerender(<Events live={view(received)} instances={[]} />);
    await user.click(screen.getByRole('button', { name: '清空视图' }));
    expect(screen.getByLabelText('事件类型')).toHaveValue('onebot');
    expect(screen.getByRole('button', { name: '恢复显示' })).toHaveAttribute('aria-pressed', 'true');
    rerender(<Events live={view([...received, event(4)])} instances={[]} />);
    expect(screen.queryByRole('button', { name: /record-4"/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '恢复显示' }));
    expect(screen.getByRole('button', { name: /record-4"/ })).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText('事件类型'), '');
    expect(screen.queryByRole('button', { name: /record-[123]"/ })).not.toBeInTheDocument();
  });
  it('does not hide low sequence events after a server stream reset', async () => {
    const user = userEvent.setup(); const { rerender } = render(<Events live={view([event(100)])} instances={[]} />);
    await user.click(screen.getByRole('button', { name: '暂停显示' }));
    await user.click(screen.getByRole('button', { name: '清空视图' }));
    rerender(<Events live={view([], 1)} instances={[]} />);
    rerender(<Events live={view([event(1)], 1)} instances={[]} />);
    expect(screen.getByRole('button', { name: /record-1"/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /record-100"/ })).not.toBeInTheDocument();
  });
});

describe('localized logs and listener availability', () => {
  it('shows Chinese filter labels while keeping wire values and combined filtering intact', async () => {
    vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
    const user = userEvent.setup();
    const log: QqLog = { time: '2026-12-04T12:00:00Z', instanceId: 'one', account: 123, direction: 'system', kind: 'lifecycle', chatType: '', chatId: 0, chatName: '', senderId: 0, senderName: '', summary: '账号已上线' };
    const { rerender } = render(<Logs live={view([])} instances={[]} />);
    await user.click(screen.getByRole('checkbox', { name: '自动滚动' }));
    rerender(<Logs live={{ ...view([]), logs: [log, { ...log, direction: 'in', kind: 'message' }, { ...log, direction: 'out', kind: 'message' }] }} instances={[]} />);
    expect(within(screen.getByLabelText('方向')).getByRole('option', { name: '系统' })).toHaveValue('system');
    expect(screen.getByRole('option', { name: '接收' })).toHaveValue('in');
    expect(screen.getByRole('option', { name: '发送' })).toHaveValue('out');
    expect(screen.getByRole('option', { name: '生命周期' })).toHaveValue('lifecycle');
    expect(within(screen.getByLabelText('类型')).getByRole('option', { name: '消息' })).toHaveValue('message');
    await user.selectOptions(screen.getByLabelText('方向'), 'in');
    await user.selectOptions(screen.getByLabelText('类型'), 'message');
    expect(screen.getByText('1 / 3 条')).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText('类型'), 'lifecycle');
    expect(screen.getByText('0 / 3 条')).toBeInTheDocument();
  });
  it('only attributes persisted listeners to their owning account', () => {
    const http = { id: 'http_api', transport: 'http_api', instanceId: 'one', state: 'listening' };
    expect(nodeAvailable(http)).toBe(true);
    expect(instanceOneBotStatus('one', [{ ...http, instanceId: null }])).toEqual({ available: false, state: '未配置节点' });
    expect(instanceOneBotStatus('one', [http])).toEqual({ available: true, state: 'HTTP 接口可用' });
    expect(instanceOneBotStatus('one', [{ ...http, state: 'disabled' }])).toEqual({ available: false, state: '未启用' });
    expect(instanceOneBotStatus('one', [{ ...http, instanceId: 'another' }])).toEqual({ available: false, state: '未配置节点' });
    expect(instanceOneBotStatus('one', [http, { transport: 'reverse_ws', instanceId: 'one', state: 'connected' }])).toEqual({ available: true, state: '1 节点已连接' });
  });
  it('flattens global reverse WS summaries so only the matching account is counted', () => {
    const summary = {
      id: 'global-one', connectionId: 'global-one', instanceId: '*', kind: 'reverse_ws', transport: 'reverse_ws',
      state: 'partial', connected: true, healthy: false, accountCount: 2, onlineCount: 2, connectedCount: 1, errorCount: 0, connections: 2,
      accounts: [
        { id: 'global:global-one:one', connectionId: 'global-one', instanceId: 'one', accountName: '账号一', uin: '1', transport: 'reverse_ws', state: 'connected', connected: true, online: true, healthy: true },
        { id: 'global:global-one:two', connectionId: 'global-one', instanceId: 'two', accountName: '账号二', uin: '2', transport: 'reverse_ws', state: 'reconnecting', connected: false, online: true, healthy: false },
      ],
    };
    const nodes = connectionNodes([{ instanceId: '*', status: summary }, { instanceId: 'one', status: null }]);
    expect(nodes).toHaveLength(2);
    expect(nodes.every(node => node.instanceId !== '*')).toBe(true);
    expect(instanceOneBotStatus('one', nodes)).toEqual({ available: true, state: '1 节点已连接' });
    expect(instanceOneBotStatus('two', nodes)).toEqual({ available: false, state: '未连接' });
    expect(instanceOneBotStatus('three', nodes)).toEqual({ available: false, state: '未配置节点' });
    expect(connectionNodes([{ instanceId: '*', status: { instanceId: '*', state: 'waiting_login', accounts: [] } }])).toEqual([]);
  });
});
