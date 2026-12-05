import { createContext, useContext, useMemo, useRef, type ReactNode } from 'react';
import { api, errorText, request, requestResponse } from '@/api';
import type { InstanceStatus } from '@/types';
import type { DebugStreamFrame, DebugStreamMessage, DebugUploadResult } from '../types';

export async function readFrames(response: Response, onFrame: (frame: DebugStreamFrame) => void) {
  if (!response.body) throw new Error('服务未返回响应流。');
  const reader = response.body.getReader(); const decoder = new TextDecoder(); let pending = ''; let terminal = false;
  const accept = (line: string) => {
    if (!line.trim()) return;
    const frame: DebugStreamFrame = JSON.parse(line);
    if (!frame || typeof frame !== 'object' || !['ok', 'failed'].includes(frame.status)) throw new Error('响应流包含无效数据。');
    onFrame(frame);
    terminal = frame.status === 'failed' || (frame.data as { type?: string } | undefined)?.type === 'response';
  };
  try {
    while (true) {
      const { value, done } = await reader.read();
      pending += decoder.decode(value, { stream: !done });
      if (pending.length > 2 * 1024 * 1024) throw new Error('响应帧过大。');
      let at; while ((at = pending.indexOf('\n')) >= 0) { accept(pending.slice(0, at)); pending = pending.slice(at + 1); }
      if (done) break;
    }
    accept(pending); if (!terminal) throw new Error('响应流提前断开，执行结果尚未确认。');
  } finally { await reader.cancel().catch(() => {}); reader.releaseLock(); }
}

export function createDebugClient(getInstances: () => InstanceStatus[]) {
  const owner = (id: string) => {
    const instance = getInstances().find(item => item.id === id);
    if (!instance) throw new Error('账号已不存在，请重新选择。');
    return instance;
  };
  const invoke = async (id: string, action: string, params: Record<string, unknown>, signal?: AbortSignal) => {
    owner(id);
    try { return await request<import('@/types').OneBotResponse>('/debug/call', { method: 'POST', body: JSON.stringify({ instanceId: id, action, params }), signal, timeoutMs: 310_000 }); }
    catch (error) { throw new Error(errorText(error)); }
  };
  return { debug: {
    invoke,
    invokeStream: async (id: string, action: string, params: Record<string, unknown>, onFrame: (frame: DebugStreamFrame) => void, signal?: AbortSignal) => {
      owner(id);
      const response = await requestResponse('/debug/call-stream', { method: 'POST', body: JSON.stringify({ instanceId: id, action, params }), signal, timeoutMs: 310_000 });
      await readFrames(response, onFrame);
    },
    upload: async (id: string, file: File, options: { signal?: AbortSignal; onProgress?: (fraction: number) => void } = {}): Promise<DebugUploadResult> => {
      owner(id);
      if (!file.size || file.size > 1536 * 1024 * 1024) throw new Error('文件大小需在 1 字节至 1.5 GiB 之间。');
      const stream = crypto.randomUUID(); const size = 256 * 1024; const total = Math.ceil(file.size / size);
      for (let index = 0; index < total; index++) {
        options.signal?.throwIfAborted();
        const bytes = new Uint8Array(await file.slice(index * size, (index + 1) * size).arrayBuffer());
        let binary = ''; for (let offset = 0; offset < bytes.length; offset += 8192) binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
        const result = await invoke(id, 'upload_file_stream', { stream_id: stream, filename: file.name, file_size: file.size, total_chunks: total, chunk_index: index, chunk_data: btoa(binary) }, options.signal);
        if (result.status !== 'ok') throw new Error(result.message || '分片上传失败。');
        options.onProgress?.((index + 1) / (total + 1));
      }
      const result = await invoke(id, 'upload_file_stream', { stream_id: stream, total_chunks: total, is_complete: true }, options.signal);
      const data = result.data as { file_path?: string } | null;
      if (result.status !== 'ok' || !data?.file_path) throw new Error(result.message || '上传未完成。');
      options.onProgress?.(1); return { status: 'ok', path: data.file_path, size: file.size };
    },
    stream: (onMessage: (message: DebugStreamMessage) => void, onStatus: (status: 'open' | 'reconnecting' | 'closed') => void) => {
      let stopped = false; const source = new EventSource('/admin/api/debug/activity');
      onStatus('reconnecting');
      source.onopen = () => onStatus('open');
      source.onmessage = event => {
        try {
          const value = JSON.parse(event.data) as DebugStreamMessage;
          if (!value || !['ready', 'event', 'action', 'dropped'].includes(value.kind)) throw new Error();
          onMessage(value);
        } catch { onMessage({ kind: 'dropped', count: 1 }); }
      };
      source.onerror = () => { if (!stopped) { onStatus('reconnecting'); void api.session().then(s => { if (!stopped && !s.authenticated) { source.close(); onStatus('closed'); window.dispatchEvent(new Event('tong:unauthorized')); } }).catch(() => {}); } };
      return () => { stopped = true; source.close(); };
    },
  }};
}
export type ApiClient = ReturnType<typeof createDebugClient>;
const Context = createContext<ApiClient | null>(null);
export function DebugApiProvider({ instances, children }: { instances: InstanceStatus[]; children: ReactNode }) {
  const latest = useRef(instances); latest.current = instances;
  const value = useMemo(() => createDebugClient(() => latest.current), []);
  return <Context.Provider value={value}>{children}</Context.Provider>;
}
export function useApi() { const value = useContext(Context); if (!value) throw new Error('调试台未初始化'); return value; }
