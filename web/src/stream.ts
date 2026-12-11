import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { API_ROOT, api, errorText } from './api';
import type { DiagnosticEvent, QqLog } from './types';

export const EVENT_LIMIT = 800;
export const LOG_LIMIT = 2000;
export interface LiveState {
  logsLoading?: boolean;
  epoch: number;
  events: DiagnosticEvent[]; logs: QqLog[]; status: 'connecting' | 'live' | 'reconnecting' | 'closed';
  gap: string; droppedEvents: number; droppedLogs: number; serverDropped: number; error: string;
}
export function appendBounded<T>(current: T[], incoming: T[], limit: number) {
  const combined = current.concat(incoming);
  return { items: combined.slice(-limit), dropped: Math.max(0, combined.length - limit) };
}
export function isDiagnostic(value: unknown): value is DiagnosticEvent {
  if (!value || typeof value !== 'object') return false;
  const v = value as DiagnosticEvent;
  return Number.isSafeInteger(v.sequence) && v.sequence >= 0 && typeof v.time === 'string' && typeof v.kind === 'string' && 'data' in v;
}
export function isQqLog(value: unknown): value is QqLog {
  if (!value || typeof value !== 'object') return false;
  const v = value as QqLog;
  return typeof v.instanceId === 'string' && typeof v.time === 'string' && typeof v.summary === 'string' && typeof v.kind === 'string';
}
export function logKey(log: QqLog) {
  return log.eventId ? `${log.streamId ?? ''}:${log.eventId}` : JSON.stringify([
    log.time, log.instanceId, log.account, log.direction, log.kind, log.chatType,
    log.chatId, log.chatName, log.senderId, log.senderName, log.summary, log.code,
  ]);
}
const snapshotNote = '重载仅合并当前内存中的 QQ 日志快照，不能恢复全部历史事件。';
function nonnegative(value: unknown): value is number { return Number.isSafeInteger(value) && (value as number) >= 0; }

export class LiveStore {
  private state: LiveState = { epoch: 0, events: [], logs: [], status: 'connecting', gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '' };
  private listeners = new Set<() => void>();
  private accountListeners = new Set<() => void>();
  private source?: EventSource;
  private timer?: ReturnType<typeof setTimeout>;
  private flushTimer?: ReturnType<typeof setTimeout>;
  private logKeys = new Set<string>();
  private logOrder: string[] = [];
  private pending: DiagnosticEvent[] = [];
  private cursor = 0;
  // The subscription boundary is NOT an accepted business-event sequence.
  private boundary = 0;
  private lossThrough = 0;
  private streamId?: string;
  private retry = 1000;
  private active = false;
  private generation = 0;
  private snapshotRequest = 0;
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  subscribeAccounts = (listener: () => void) => { this.accountListeners.add(listener); return () => { this.accountListeners.delete(listener); }; };
  private invalidateAccounts() { this.accountListeners.forEach(fn => fn()); }
  snapshot = () => this.state;
  private update(patch: Partial<LiveState>) { this.state = { ...this.state, ...patch }; this.listeners.forEach(fn => fn()); }
  private reset(streamId?: string) {
    this.generation++; this.cursor = 0; this.boundary = 0; this.lossThrough = 0;
    this.streamId = streamId; this.pending = []; this.logKeys.clear(); this.logOrder = [];
    clearTimeout(this.flushTimer); this.flushTimer = undefined;
    this.update({ epoch: this.state.epoch + 1, events: [], logs: [] });
    this.invalidateAccounts();
  }
  private reportLoss(from: number, to: number, reason: string) {
    const count = Math.max(0, to - Math.max(from - 1, this.lossThrough, this.cursor));
    this.lossThrough = Math.max(this.lossThrough, to);
    this.update({ serverDropped: this.state.serverDropped + count, gap: `${reason}：${from}–${to}。${snapshotNote}` });
    this.invalidateAccounts();
  }
  accept(value: unknown) {
    if (!value || typeof value !== 'object' || !('kind' in value) || !('data' in value)) {
      this.update({ gap: '收到无效事件帧，已跳过。' }); return;
    }
    const frame = value as { kind: string; streamId?: string; data: Record<string, unknown> | null };
    const data = frame.data && typeof frame.data === 'object' ? frame.data : {};
    const streamId = typeof frame.streamId === 'string' && frame.streamId ? frame.streamId : undefined;
    if (value.kind === 'dropped') {
      this.invalidateAccounts();
      const count = Number(data.count);
      this.update({ serverDropped: this.state.serverDropped + (Number.isSafeInteger(count) && count > 0 ? count : 0), gap: '服务端缓冲区已丢弃部分事件，当前列表不是完整历史。' });
      return;
    }
    if (value.kind === 'stream_reset') {
      this.reset(streamId);
      this.update({ gap: data.code === 'EVENT_STREAM_RESTARTED'
        ? `服务已重启，事件流已重置；重启前未接收的事件数量无法确定。${snapshotNote}`
        : `服务端事件流已重置，原游标无法续接。${snapshotNote}` });
      if (streamId && nonnegative(data.baseline)) {
        this.boundary = data.baseline;
        if (this.active) void this.reloadLogs();
      } else {
        this.source?.close(); this.source = undefined; clearTimeout(this.timer);
        this.update({ status: 'reconnecting' });
        if (this.active) this.timer = setTimeout(() => this.connect(), 0);
      }
      return;
    }
    if (value.kind === 'stream_ready' || value.kind === 'gap' || value.kind === 'stream_gap') {
      this.invalidateAccounts();
      if (streamId && ((this.streamId && streamId !== this.streamId)
        || (!this.streamId && this.cursor > 0 && nonnegative(data.baseline)))) {
        this.reset(streamId);
        this.update({ gap: `服务实例已变化，旧游标无法续接。${snapshotNote}` });
      }
      if (streamId) this.streamId = streamId;
      if (value.kind !== 'stream_ready') {
        if (nonnegative(data.from) && nonnegative(data.to) && data.from > 0 && data.to >= data.from) {
          this.reportLoss(data.from, data.to, data.code === 'EVENT_BUFFER_OVERFLOW' ? '服务端缓冲区溢出，已丢失事件' : '断线期间错过事件，服务端不支持历史回放');
        } else {
          const missed = data.missed;
          this.update({ serverDropped: this.state.serverDropped + (nonnegative(missed) ? missed : 0), gap: data.code === 'EVENT_REPLAY_UNAVAILABLE'
            ? `服务端不支持历史回放，无法确认旧游标对应的遗漏范围。${snapshotNote}`
            : `服务端报告事件丢失，遗漏范围无法确定。${snapshotNote}` });
        }
      }
      // Only the explicit handshake boundary establishes where this subscription starts.
      // Never consume a control frame's sequence, including legacy gap frames.
      if (streamId && nonnegative(data.baseline)) {
        this.boundary = Math.max(this.boundary, data.baseline);
        if (this.active) void this.reloadLogs();
      }
      return;
    }
    if (!isDiagnostic(value)) { this.update({ gap: '收到无效事件帧，已跳过。' }); return; }
    if (streamId && this.streamId && streamId !== this.streamId) {
      this.reset(streamId);
      this.update({ gap: `服务实例已变化，旧游标无法续接。${snapshotNote}` });
      if (this.active) void this.reloadLogs();
    }
    if (streamId) this.streamId = streamId;
    if (value.sequence <= this.cursor) return;
    const expected = Math.max(this.cursor, this.boundary, this.lossThrough) + 1;
    if (value.sequence > expected) {
      this.reportLoss(expected, value.sequence - 1, '事件序号存在缺口');
    }
    this.cursor = value.sequence;
    this.pending.push(value);
    if (this.pending.length >= 100) this.flush();
    else if (!this.flushTimer) this.flushTimer = setTimeout(() => this.flush(), 80);
  }
  flush() {
    clearTimeout(this.flushTimer); this.flushTimer = undefined;
    if (!this.pending.length) return;
    const batch = this.pending.splice(0);
    const events = appendBounded(this.state.events, batch, EVENT_LIMIT);
    const candidates = batch.map(e => e.log ?? (e.kind === 'qq_log' ? e.data : null)).filter(isQqLog);
    const seen = this.logKeys;
    const incomingLogs: Array<{ log: QqLog; key: string }> = [];
    for (const log of candidates) {
      const key = logKey(log);
      if (seen.has(key)) continue;
      seen.add(key);
      incomingLogs.push({ log, key });
    }
    const overflow = Math.max(0, this.state.logs.length + incomingLogs.length - LOG_LIMIT);
    for (const key of this.logOrder.splice(0, overflow)) this.logKeys.delete(key);
    for (const item of incomingLogs) this.logOrder.push(item.key);
    const logs = incomingLogs.length
      ? appendBounded(this.state.logs, incomingLogs.map(item => item.log), LOG_LIMIT)
      : { items: this.state.logs, dropped: 0 };
    this.update({ events: events.items, logs: logs.items, droppedEvents: this.state.droppedEvents + events.dropped, droppedLogs: this.state.droppedLogs + logs.dropped });
    if (batch.some(event => event.kind === 'account')) this.invalidateAccounts();
  }
  async reloadLogs() {
    const generation = this.generation;
    const request = ++this.snapshotRequest;
    this.update({ logsLoading: true });
    try {
      const snapshot = (await api.logs()).filter(isQqLog);
      if (generation !== this.generation || request !== this.snapshotRequest) return;
      this.flush();
      const merged = [...new Map(snapshot.concat(this.state.logs)
        .filter(log => !this.streamId || !log.streamId || log.streamId === this.streamId)
        .map(log => [logKey(log), log])).values()].sort((a, b) => Date.parse(a.time) - Date.parse(b.time));
      const logs = merged.slice(-LOG_LIMIT);
      this.logOrder = logs.map(logKey);
      this.logKeys = new Set(this.logOrder);
      this.update({ logs, droppedLogs: Math.max(this.state.droppedLogs, merged.length - LOG_LIMIT), error: '' });
    } catch (error) { if (generation === this.generation && request === this.snapshotRequest) this.update({ error: errorText(error) }); }
    finally { if (generation === this.generation && request === this.snapshotRequest) this.update({ logsLoading: false }); }
  }
  start() {
    this.active = true; this.generation++;
    this.connect();
    return () => this.stop();
  }
  private connect() {
    if (!this.active) return;
    const source = new EventSource(`${API_ROOT}/events?after=${Math.max(this.cursor, this.boundary)}${this.streamId ? `&streamId=${encodeURIComponent(this.streamId)}` : ''}`);
    this.source = source;
    const current = () => this.active && this.source === source;
    source.onopen = () => { if (current()) { this.retry = 1000; this.update({ status: 'live' }); } };
    const receive = (event: MessageEvent<string>) => {
      if (!current()) return;
      if (event.data.length > 262144) { this.update({ gap: '事件帧超过 256 KiB，已跳过。' }); return; }
      try { this.accept(JSON.parse(event.data)); } catch { this.update({ gap: '收到无法解析的事件，已跳过。' }); }
    };
    source.onmessage = receive;
    source.addEventListener('diagnostic', receive as EventListener);
    source.onerror = () => {
      if (!current()) return;
      source.close(); this.source = undefined; clearTimeout(this.timer); this.update({ status: 'reconnecting' });
      const generation = this.generation;
      this.timer = setTimeout(async () => {
        if (!this.active || generation !== this.generation) return;
        try {
          const session = await api.session();
          if (!this.active || generation !== this.generation) return;
          if (!session.authenticated) { window.dispatchEvent(new Event('tong:unauthorized')); return; }
        } catch { /* Network recovery is retried below. */ }
        if (this.active && generation === this.generation) this.connect();
      }, this.retry);
      this.retry = Math.min(15000, this.retry * 2);
    };
  }
  stop() {
    this.active = false; this.generation++; this.source?.close();
    clearTimeout(this.timer); clearTimeout(this.flushTimer); this.flush();
    this.update({ status: 'closed' });
  }
}
export function useLiveStore() {
  const [store] = useState(() => new LiveStore());
  useEffect(() => store.start(), [store]);
  return store;
}

/** Snapshot selection keeps unrelated protocol traffic out of the page render tree. */
export function useLiveSelector<T>(store: LiveStore, select: (state: LiveState) => T) {
  const snapshot = useMemo(() => {
    let previous: T;
    let initialized = false;
    return () => {
      const next = select(store.snapshot());
      if (initialized && (Object.is(previous, next) || (previous !== null && next !== null
        && typeof previous === 'object' && typeof next === 'object'
        && Object.keys(previous).length === Object.keys(next).length
        && Object.keys(next).every(key => Object.is(Reflect.get(previous as object, key), Reflect.get(next, key)))))) return previous;
      initialized = true;
      return previous = next;
    };
  }, [store, select]);
  return useSyncExternalStore(store.subscribe, snapshot);
}

export function useLiveData(store: LiveStore) {
  const state = useSyncExternalStore(store.subscribe, store.snapshot);
  const reloadLogs = useCallback(() => store.reloadLogs(), [store]);
  return { ...state, reloadLogs };
}

export function useLive() {
  return useLiveData(useLiveStore());
}
