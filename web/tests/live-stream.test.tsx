import { act, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { Events } from '../src/LogViewer';
import { api } from '../src/api';
import { LiveStore, useLive, useLiveSelector, type LiveState } from '../src/stream';

class FakeEventSource {
  static connections: FakeEventSource[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: MessageEvent<string>) => void) | null = null;
  onerror: (() => void) | null = null;
  close = vi.fn();
  addEventListener() {}
  constructor(public url: string) { FakeEventSource.connections.push(this); }
  receive(value: unknown) { this.onmessage?.(new MessageEvent('message', { data: JSON.stringify(value) })); }
}
function Harness() {
  const live = useLive();
  return <><Events live={live} instances={[]} /><output aria-label="日志数">{live.logs.length}</output></>;
}
function setup() {
  vi.useFakeTimers(); FakeEventSource.connections = [];
  vi.stubGlobal('EventSource', FakeEventSource);
  vi.spyOn(api, 'session').mockResolvedValue({ authenticated: true });
  vi.spyOn(api, 'logs').mockResolvedValue([]);
  return render(<Harness />);
}
const hello = (streamId: string, baseline: number, kind = 'stream_ready', code = 'STREAM_STARTED') => ({ kind, streamId, data: { code, baseline, replay: 'none' } });
const event = (sequence: number, streamId = 'a') => ({ sequence, streamId, time: '2026-12-05T00:00:00Z', kind: 'qq_log', instanceId: 'one', data: {
  eventId: String(sequence), streamId, time: '2026-12-05T00:00:00Z', instanceId: 'one', kind: 'message', summary: `message-${sequence}`,
} });
afterEach(() => vi.useRealTimers());

it('invalidates accounts for state changes and reconnects without reacting to ordinary traffic', () => {
  vi.useFakeTimers();
  const store = new LiveStore(); const changed = vi.fn();
  const unsubscribe = store.subscribeAccounts(changed);
  store.accept(hello('a', 0)); expect(changed).toHaveBeenCalledOnce(); changed.mockClear();
  store.accept({ ...event(1), kind: 'request' }); store.flush();
  expect(changed).not.toHaveBeenCalled();
  store.accept({ ...event(2), kind: 'account', data: { state: 'waiting-for-scan' } });
  store.accept({ ...event(3), kind: 'account', data: { state: 'online-verified' } });
  vi.advanceTimersByTime(80);
  expect(changed).toHaveBeenCalledOnce();
  store.accept(hello('a', 3, 'stream_ready', 'STREAM_RESUMED'));
  expect(changed).toHaveBeenCalledTimes(2);
  unsubscribe(); store.accept({ ...event(4), kind: 'account' }); store.flush();
  expect(changed).toHaveBeenCalledTimes(2);
});

it('renders the first real event, merges its snapshot, and normally reconnects with a scoped cursor', async () => {
  const view = setup(); const first = FakeEventSource.connections[0];
  vi.mocked(api.logs).mockResolvedValue([event(41).data as Awaited<ReturnType<typeof api.logs>>[number]]);
  await act(async () => {
    first.onopen?.(); first.receive(hello('a', 40)); first.receive(event(41));
    await vi.advanceTimersByTimeAsync(100);
  });
  expect(screen.getByRole('button', { name: /message-41/ })).toBeInTheDocument();
  expect(screen.getByLabelText('日志数')).toHaveTextContent('1');
  expect(screen.queryByText(/截断|缺口|不支持历史回放/)).not.toBeInTheDocument();
  await act(async () => { first.onerror?.(); await vi.advanceTimersByTimeAsync(1100); });
  const second = FakeEventSource.connections[1];
  expect(second.url).toBe('/admin/api/events?after=41&streamId=a');
  await act(async () => {
    second.onopen?.(); second.receive(hello('a', 41, 'stream_ready', 'STREAM_RESUMED'));
    second.receive(event(41)); second.receive(event(42));
    first.receive(event(999)); // queued callback from a closed connection
    await vi.advanceTimersByTimeAsync(100);
  });
  expect(screen.getAllByRole('button', { name: /message-41/ })).toHaveLength(1);
  expect(screen.getByRole('button', { name: /message-42/ })).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: /message-999/ })).not.toBeInTheDocument();
  view.unmount(); expect(second.close).toHaveBeenCalled();
});

it('shows real loss and server restart distinctly, and accepts low sequence events without reconnect loops', async () => {
  const view = setup(); const first = FakeEventSource.connections[0];
  await act(async () => {
    first.receive(hello('a', 0)); first.receive(event(1));
    first.receive({ kind: 'stream_gap', streamId: 'a', sequence: 5, data: { code: 'EVENT_BUFFER_OVERFLOW', from: 2, to: 4, missed: 3 } });
    first.receive(event(5)); await vi.advanceTimersByTimeAsync(100);
  });
  expect(screen.getByText(/服务端缓冲区溢出/)).toBeInTheDocument();
  expect(screen.getByText(/已确认丢失 3 条事件/)).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /message-5/ })).toBeInTheDocument();
  await act(async () => {
    first.receive(hello('b', 0, 'stream_reset', 'EVENT_STREAM_RESTARTED'));
    first.receive(event(1, 'b')); await vi.advanceTimersByTimeAsync(100);
  });
  expect(screen.getByText(/服务已重启/)).toBeInTheDocument();
  expect(screen.getByText(/不能恢复全部历史事件/)).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /message-1/ })).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: /message-5/ })).not.toBeInTheDocument();
  expect(FakeEventSource.connections).toHaveLength(1);
  await act(async () => { first.onerror?.(); await vi.advanceTimersByTimeAsync(1100); });
  expect(FakeEventSource.connections[1].url).toBe('/admin/api/events?after=1&streamId=b');
  view.unmount();
});

it('reconnects from a handshake boundary before any business event without treating control sequence as a cursor', async () => {
  const view = setup(); const first = FakeEventSource.connections[0];
  await act(async () => {
    first.receive({ ...hello('a', 50), sequence: 999 });
    first.onerror?.(); await vi.advanceTimersByTimeAsync(1100);
  });
  expect(FakeEventSource.connections[1].url).toBe('/admin/api/events?after=50&streamId=a');
  view.unmount();
});

it('isolates status and log subscribers while retaining events across page changes', () => {
  const store = new LiveStore(); const statusRender = vi.fn(); const logsRender = vi.fn();
  const selectStatus = (state: LiveState) => state.status;
  const selectLogs = (state: LiveState) => ({ logs: state.logs, epoch: state.epoch });
  function Status() { statusRender(); return <output>{useLiveSelector(store, selectStatus)}</output>; }
  function Logs() { logsRender(); return <output aria-label="retained">{useLiveSelector(store, selectLogs).logs.length}</output>; }
  const view = render(<><Status /><Logs /></>);
  const statusBefore = statusRender.mock.calls.length; const logsBefore = logsRender.mock.calls.length;
  act(() => { for (let sequence = 1; sequence <= 100; sequence++) store.accept({ sequence, time: '2026-12-05T00:00:00Z', kind: 'request', data: {} }); store.flush(); });
  expect(statusRender).toHaveBeenCalledTimes(statusBefore);
  expect(logsRender).toHaveBeenCalledTimes(logsBefore);
  act(() => { store.accept(event(101)); store.flush(); });
  expect(statusRender).toHaveBeenCalledTimes(statusBefore);
  expect(screen.getByLabelText('retained')).toHaveTextContent('1');
  view.rerender(<Status />);
  act(() => { store.accept(event(102)); store.flush(); });
  view.rerender(<><Status /><Logs /></>);
  expect(screen.getByLabelText('retained')).toHaveTextContent('2');
  act(() => store.stop());
  expect(screen.getByText('closed')).toBeInTheDocument();
});
