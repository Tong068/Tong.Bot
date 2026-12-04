import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from '../src/api';
import { EVENT_LIMIT, LOG_LIMIT, LiveStore, appendBounded } from '../src/stream';
import type { DiagnosticEvent } from '../src/types';

function event(sequence: number, kind = 'qq_log'): DiagnosticEvent { return { sequence, time: '2026-12-04T10:00:00Z', kind, instanceId: 'one', data: { time: '2026-12-04T10:00:00Z', instanceId: 'one', summary: String(sequence), kind: 'message', direction: 'in' } }; }
afterEach(() => vi.useRealTimers());
describe('bounded live stream', () => {
  it('counts dropped control frames before sequence deduplication', () => {
    const store = new LiveStore(); store.accept(event(5)); store.flush();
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
});
