import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../src/api';
import { EVENT_LIMIT, LOG_LIMIT, LiveStore, appendBounded } from '../src/stream';
import type { DiagnosticEvent } from '../src/types';

function event(sequence: number, kind = 'qq_log'): DiagnosticEvent { return { sequence, time: '2026-12-04T10:00:00Z', kind, instanceId: 'one', data: { time: '2026-12-04T10:00:00Z', instanceId: 'one', summary: String(sequence), kind: 'message', direction: 'in' } }; }
afterEach(() => vi.useRealTimers());
describe('bounded live stream', () => {
  it('counts dropped control frames before sequence deduplication', () => {
    const store = new LiveStore();
    store.accept({ kind: 'stream_ready', streamId: 'a', data: { baseline: 4 } });
    store.accept(event(5)); store.flush();
    store.accept({ ...event(0, 'dropped'), data: { count: 3 } }); store.accept({ ...event(0, 'dropped'), data: { count: 2 } });
    expect(store.snapshot().serverDropped).toBe(5); expect(store.snapshot().gap).toContain('丢弃');
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([5]); store.stop();
  });
  it('bounds both buffers, ignores replayed records, and reports gaps', () => {
    const store = new LiveStore();
    for (let sequence = 1; sequence <= 2200; sequence++) store.accept(event(sequence)); store.flush();
    expect(store.snapshot().events).toHaveLength(EVENT_LIMIT); expect(store.snapshot().logs).toHaveLength(LOG_LIMIT);
    expect(store.snapshot().droppedLogs).toBe(200); expect(store.snapshot().droppedEvents).toBe(1400);
    store.accept(event(2200)); store.flush(); expect(store.snapshot().droppedLogs).toBe(200);
    store.accept(event(2203)); expect(store.snapshot().gap).toContain('2201–2202'); store.stop();
  });
  it('reaccepts a legacy log after its cached key leaves the bounded window', () => {
    const store = new LiveStore();
    for (let sequence = 1; sequence <= LOG_LIMIT; sequence++) store.accept(event(sequence));
    store.flush();
    const evicted = event(1).data as import('../src/types').QqLog;
    store.accept(event(LOG_LIMIT + 1)); store.flush();
    store.accept({ ...event(LOG_LIMIT + 2), data: evicted }); store.flush();
    expect(store.snapshot().logs).toHaveLength(LOG_LIMIT);
    expect(store.snapshot().droppedLogs).toBe(2);
    expect(store.snapshot().logs.at(-1)?.summary).toBe(evicted.summary);
    store.stop();
  });
  it('resets the cursor on server restart and accepts new low sequence numbers', () => {
    const store = new LiveStore(); store.accept(event(200)); store.flush();
    store.accept({ ...event(0, 'stream_reset'), data: { code: 'invalid_cursor' } });
    expect(store.snapshot().epoch).toBe(1);
    store.accept(event(1)); store.flush();
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([1]); expect(store.snapshot().logs).toHaveLength(1); expect(store.snapshot().gap).toContain('重置'); store.stop();
  });
  it('reconnects with the latest after cursor and closes connections when stopped', async () => {
    vi.useFakeTimers();
    const connections: FakeEventSource[] = [];
    class FakeEventSource {
      onopen: (() => void) | null = null; onmessage: ((e: MessageEvent<string>) => void) | null = null; onerror: (() => void) | null = null;
      close = vi.fn(); addEventListener() {}
      constructor(public url: string) { connections.push(this); }
    }
    vi.stubGlobal('EventSource', FakeEventSource); vi.spyOn(api, 'logs').mockResolvedValue([]); vi.spyOn(api, 'session').mockResolvedValue({ authenticated: true });
    const store = new LiveStore(); store.start(); expect(connections[0].url).toBe('/admin/api/events?after=0');
    connections[0].onmessage?.(new MessageEvent('message', { data: JSON.stringify(event(17)) })); connections[0].onerror?.();
    await vi.advanceTimersByTimeAsync(1100); expect(connections[1].url).toBe('/admin/api/events?after=17');
    store.accept({ ...event(0, 'stream_reset'), data: {} }); await vi.advanceTimersByTimeAsync(1);
    expect(connections[2].url).toBe('/admin/api/events?after=0'); store.stop(); expect(connections[2].close).toHaveBeenCalled();
  });
  it('rejects malformed diagnostic frames and retains the newest items', () => {
    const store = new LiveStore(); store.accept({ sequence: '3', kind: 'qq_log' }); expect(store.snapshot().gap).toContain('无效');
    expect(appendBounded([1, 2], [3, 4], 3)).toEqual({ items: [2, 3, 4], dropped: 1 }); store.stop();
  });
  it('does not duplicate a snapshot entry when its SSE replay arrives later', async () => {
    const record = event(1).data as import('../src/types').QqLog;
    vi.spyOn(api, 'logs').mockResolvedValue([record]); const store = new LiveStore();
    await store.reloadLogs(); store.accept(event(1)); store.flush();
    expect(store.snapshot().logs).toHaveLength(1); expect(store.snapshot().events).toHaveLength(1); store.stop();
  });
  it('never consumes a same-sequence control frame or claims unsupported replay is truncation', () => {
    const store = new LiveStore();
    store.accept({ ...event(1, 'gap'), data: { code: 'EVENT_REPLAY_UNAVAILABLE' } });
    store.accept(event(1)); store.flush();
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([1]);
    expect(store.snapshot().gap).toContain('不支持历史回放');
    expect(store.snapshot().gap).not.toContain('截断');
    expect(store.snapshot().serverDropped).toBe(0); store.stop();
  });
  it('establishes the first subscription boundary without treating existing history as loss', () => {
    const store = new LiveStore();
    store.accept({ kind: 'stream_ready', streamId: 'a', data: { baseline: 80, replay: 'none' } });
    store.accept({ ...event(81), streamId: 'a' }); store.flush();
    expect(store.snapshot().gap).toBe('');
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([81]); store.stop();
  });
  it('does not compare a legacy connection-local cursor with a new scoped sequence', () => {
    const store = new LiveStore(); store.accept(event(999)); store.flush();
    store.accept({ kind: 'stream_gap', streamId: 'a', data: { code: 'EVENT_REPLAY_UNAVAILABLE', baseline: 0 } });
    store.accept({ ...event(1), streamId: 'a' }); store.flush();
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([1]);
    expect(store.snapshot().gap).toContain('无法确认旧游标'); store.stop();
  });
  it('counts overflow and reconnect ranges once while accepting the next real sequence', () => {
    const store = new LiveStore(); store.accept(event(1));
    const gap = { kind: 'stream_gap', streamId: 'a', sequence: 5, data: { code: 'EVENT_BUFFER_OVERFLOW', from: 2, to: 4, missed: 3 } };
    store.accept(gap); store.accept(gap);
    store.accept({ ...event(5), streamId: 'a' }); store.flush();
    expect(store.snapshot().serverDropped).toBe(3);
    expect(store.snapshot().gap).toContain('缓冲区溢出');
    expect(store.snapshot().events.map(e => e.sequence)).toEqual([1, 5]);
    store.accept({ kind: 'stream_gap', streamId: 'a', data: { code: 'EVENT_REPLAY_UNAVAILABLE', baseline: 8, from: 6, to: 8 } });
    store.accept({ ...event(9), streamId: 'a' }); store.flush();
    expect(store.snapshot().serverDropped).toBe(6);
    expect(store.snapshot().gap).toContain('断线期间'); store.stop();
  });
  it('merges snapshots and in-flight logs by identity, preserves identical but distinct messages, and keeps loss warnings', async () => {
    const base = event(1).data as import('../src/types').QqLog;
    const first = { ...base, streamId: 'a', eventId: 'one' };
    const second = { ...base, streamId: 'a', eventId: 'two' };
    let resolve!: (logs: typeof first[]) => void;
    vi.spyOn(api, 'logs').mockImplementation(() => new Promise(r => { resolve = r; }));
    const store = new LiveStore();
    store.accept({ kind: 'stream_ready', streamId: 'a', data: { baseline: 0 } });
    const loading = store.reloadLogs();
    store.accept({ ...event(1), streamId: 'a', data: first });
    store.accept({ ...event(2), streamId: 'a', data: second });
    store.accept({ kind: 'stream_gap', data: { code: 'EVENT_BUFFER_OVERFLOW', from: 3, to: 3 } });
    resolve([first]); await loading;
    expect(store.snapshot().logs.map(log => log.eventId)).toEqual(['one', 'two']);
    expect(store.snapshot().gap).toContain('缓冲区溢出');
    const reloading = store.reloadLogs(); resolve([second, first]); await reloading;
    store.accept({ ...event(4), streamId: 'a', data: first }); store.flush();
    expect(store.snapshot().logs).toHaveLength(2); store.stop();
  });
  it('discards snapshots from before a restart and out-of-order reload responses', async () => {
    const old = { ...(event(1).data as import('../src/types').QqLog), streamId: 'old', eventId: 'old' };
    const fresh = { ...old, streamId: 'new', eventId: 'fresh' };
    const resolves: ((logs: typeof old[]) => void)[] = [];
    vi.spyOn(api, 'logs').mockImplementation(() => new Promise(r => resolves.push(r)));
    const store = new LiveStore();
    const stale = store.reloadLogs();
    store.accept({ kind: 'stream_reset', streamId: 'new', data: { code: 'EVENT_STREAM_RESTARTED', baseline: 0 } });
    const latest = store.reloadLogs();
    resolves[1]([fresh]); await latest; resolves[0]([old]); await stale;
    expect(store.snapshot().logs).toEqual([fresh]);
    const earlier = store.reloadLogs(); const later = store.reloadLogs();
    resolves[3]([fresh]); await later; resolves[2]([{ ...fresh, eventId: 'stale' }]); await earlier;
    expect(store.snapshot().logs).toEqual([fresh]); store.stop();
  });
  it('orders merged log timestamps with differing fractional precision chronologically', async () => {
    const base = event(1).data as import('../src/types').QqLog;
    const early = { ...base, eventId: 'early', time: '2026-12-05T00:00:00Z' };
    const late = { ...base, eventId: 'late', time: '2026-12-05T00:00:00.100Z' };
    vi.spyOn(api, 'logs').mockResolvedValue([late]);
    const store = new LiveStore(); store.accept({ ...event(1), data: early });
    await store.reloadLogs();
    expect(store.snapshot().logs.map(log => log.eventId)).toEqual(['early', 'late']); store.stop();
  });
});
