import { useEffect, useState, useSyncExternalStore } from 'react';
import { API_ROOT, api, errorText } from './api';
import type { DiagnosticEvent, QqLog } from './types';

export const EVENT_LIMIT = 800;
export const LOG_LIMIT = 2000;
export interface LiveState {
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
export function logKey(log: QqLog) { return JSON.stringify(log); }

export class LiveStore {
  private state: LiveState = { epoch: 0, events: [], logs: [], status: 'connecting', gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '' };
  private listeners = new Set<() => void>();
  private source?: EventSource;
  private timer?: ReturnType<typeof setTimeout>;
  private flushTimer?: ReturnType<typeof setTimeout>;
  private pending: DiagnosticEvent[] = [];
  private cursor = 0;
  private retry = 1000;
  private active = false;
  private generation = 0;
  private snapshotOverlap = new Set<string>();
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.state;
  private update(patch: Partial<LiveState>) { this.state = { ...this.state, ...patch }; this.listeners.forEach(fn => fn()); }
  accept(value: unknown) {
    if (!isDiagnostic(value)) { this.update({ gap: '收到无效事件帧，已跳过。' }); return; }
    if (value.kind === 'dropped') {
      const count = Number((value.data as { count?: unknown } | null)?.count);
      this.update({ serverDropped: this.state.serverDropped + (Number.isSafeInteger(count) && count > 0 ? count : 0), gap: '服务端缓冲区已丢弃部分事件，当前列表不是完整历史。' });
      return;
    }
    if (value.kind === 'stream_reset') {
      this.generation++; this.cursor = 0; this.pending = []; this.snapshotOverlap.clear(); clearTimeout(this.flushTimer); this.flushTimer = undefined;
      this.source?.close(); clearTimeout(this.timer);
      this.update({ epoch: this.state.epoch + 1, events: [], logs: [], status: 'reconnecting', gap: '服务端事件流已重置，已从新游标重新连接；重启前的历史可能不可恢复。' });
      if (this.active) { this.timer = setTimeout(() => this.connect(), 0); void this.reloadLogs(); }
      return;
    }
    if (value.kind === 'gap' || value.kind === 'stream_gap') {
      this.update({ gap: '服务端回放已截断，部分事件不可恢复。可重新载入 QQ 日志快照。' });
    }
    if (value.sequence <= this.cursor) return;
    if ((this.cursor > 0 && value.sequence > this.cursor + 1) || (this.cursor === 0 && value.sequence > 1)) {
      this.update({ gap: `事件序号存在缺口：${this.cursor + 1}–${value.sequence - 1}，当前列表不是完整历史。` });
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
    const incomingLogs = batch.filter(e => e.kind === 'qq_log').map(e => e.data).filter(isQqLog).filter(log => {
      const key = logKey(log);
      if (this.snapshotOverlap.delete(key)) return false;
      return true;
    });
    const logs = appendBounded(this.state.logs, incomingLogs, LOG_LIMIT);
    this.update({ events: events.items, logs: logs.items, droppedEvents: this.state.droppedEvents + events.dropped, droppedLogs: this.state.droppedLogs + logs.dropped });
  }
  async reloadLogs() {
    const generation = this.generation;
    try {
      const snapshot = (await api.logs()).filter(isQqLog);
      if (generation !== this.generation) return;
      this.flush();
      const seen = new Set(snapshot.map(logKey));
      const alreadyReceived = new Set(this.state.logs.map(logKey));
      this.snapshotOverlap = new Set([...seen].filter(key => !alreadyReceived.has(key)));
      const merged = snapshot.concat(this.state.logs.filter(log => !seen.has(logKey(log)))).sort((a, b) => a.time.localeCompare(b.time));
      this.update({ logs: merged.slice(-LOG_LIMIT), droppedLogs: Math.max(this.state.droppedLogs, merged.length - LOG_LIMIT), error: '' });
    } catch (error) { if (generation === this.generation) this.update({ error: errorText(error) }); }
  }
  start() {
    this.active = true; this.generation++;
    this.connect(); void this.reloadLogs();
    return () => this.stop();
  }
  private connect() {
    if (!this.active) return;
    this.source = new EventSource(`${API_ROOT}/events?after=${this.cursor}`);
    this.source.onopen = () => { this.retry = 1000; this.update({ status: 'live' }); };
    const receive = (event: MessageEvent<string>) => {
      if (event.data.length > 262144) { this.update({ gap: '事件帧超过 256 KiB，已跳过。' }); return; }
      try { this.accept(JSON.parse(event.data)); } catch { this.update({ gap: '收到无法解析的事件，已跳过。' }); }
    };
    this.source.onmessage = receive;
    this.source.addEventListener('diagnostic', receive as EventListener);
    this.source.onerror = () => {
      this.source?.close(); this.update({ status: 'reconnecting' });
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
export function useLive() {
  const [store] = useState(() => new LiveStore());
  const state = useSyncExternalStore(store.subscribe, store.snapshot);
  useEffect(() => store.start(), [store]);
  return { ...state, reloadLogs: () => store.reloadLogs() };
}
