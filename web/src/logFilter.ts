import type { QqLog } from './types';

// 实时缓冲区追加时复用旧对象，快照替换时生成新对象。仅保留本次搜索的布尔结果，
// 不按可能跨流重复的 ID 缓存，也不让已淘汰的正文继续占用内存。
export function memoizeMatch<T extends object>(matches: (item: T) => boolean) {
  const results = new WeakMap<T, boolean>();
  return (item: T) => {
    const cached = results.get(item);
    if (cached !== undefined) return cached;
    const match = matches(item);
    results.set(item, match);
    return match;
  };
}

export function createLogSearch(query: string) {
  if (!query) return null;
  const term = query.toLocaleLowerCase();
  return memoizeMatch((log: QqLog) => {
    const text = `${log.summary} ${log.content ?? ''} ${log.account} ${log.accountName ?? ''} ${log.instanceId} `
      + `${log.senderName} ${log.senderId} ${log.chatName} ${log.chatId} ${log.code ?? ''} `
      + `${log.requestId ?? ''} ${log.parentRequestId ?? ''} ${log.operation ?? ''}`;
    if (text.toLocaleLowerCase().includes(term)) return true;
    if (log.operation !== 'sign-http' || !log.details) return false;
    const { diagnosticCode, remoteCode, remoteApiCode, httpStatus, remoteRequestId, route, action, platform, stage } = log.details;
    return [diagnosticCode, remoteCode, remoteApiCode, httpStatus, remoteRequestId, route, action, platform, stage]
      .some(value => (typeof value === 'string' || typeof value === 'number') && String(value).toLocaleLowerCase().includes(term));
  });
}

export function filterLogs(
  logs: QqLog[], account: string, direction: string, kind: string,
  query: string | ReturnType<typeof createLogSearch>, level = '', category = '', view = 'all',
) {
  const matches = typeof query === 'string' ? createLogSearch(query) : query;
  if (!account && !direction && !kind && !level && !category && view === 'all' && !matches) return logs;
  return logs.filter(log => (!account || log.instanceId === account)
    && (!direction || log.direction === direction) && (!kind || log.kind === kind)
    && (!level || (log.level ?? 'INFO') === level) && (!category || log.category === category)
    && (view !== 'messages' || log.kind === 'message')
    && (view !== 'errors' || log.level === 'WARN' || log.level === 'ERROR')
    && (!matches || matches(log)));
}
