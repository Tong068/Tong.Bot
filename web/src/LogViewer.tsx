import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { createLogSearch, filterLogs, memoizeMatch } from './logFilter';
export { filterLogs } from './logFilter';
import { useVirtualizer } from '@tanstack/react-virtual';
import { Download, Pause, Play, RefreshCw } from 'lucide-react';
import { exportJsonLines, signingSummary } from './api';
import type { DiagnosticEvent, InstanceStatus, QqLog } from './types';
import type { LiveState } from './stream';
import { useLiveSelector, type LiveStore } from './stream';
import { Badge, CopyButton, Empty, Field, Modal, Notice, JsonView, timeLabel } from './ui';
import { SigningFields } from './SigningFields';

export type LiveData = LiveState & { reloadLogs: () => Promise<void> };
const noEvents: DiagnosticEvent[] = [];
const selectLogState = ({ events: _events, ...state }: LiveState) => ({ ...state, events: noEvents });
export function LiveLogs({ store, ...props }: { store: LiveStore; instances: InstanceStatus[]; initialAccount?: string }) {
  const state = useLiveSelector(store, selectLogState);
  const reloadLogs = useCallback(() => store.reloadLogs(), [store]);
  return <Logs {...props} live={{ ...state, reloadLogs }} />;
}
import { logDirectionName, logKindName, logCategoryName, logLevelName } from './display';
export { logDirectionName, logKindName } from './display';
export function StreamHealth({ live }: { live: LiveState }) {
  return <><div className="stream-health"><Badge tone={live.status === 'live' ? 'good' : 'warn'}>{({ live: '实时连接', connecting: '连接中', reconnecting: '正在重连', closed: '已断开' })[live.status]}</Badge><span>已确认丢失 {live.serverDropped} 条事件 · 本地淘汰 {live.droppedLogs} 条日志 / {live.droppedEvents} 条事件</span></div><Notice kind="warning">{live.gap}</Notice><Notice kind="error">{live.error}</Notice></>;
}

// 虚拟列表滚动时只更新外层定位，未变的行无需重新格式化时间和构建操作区。
const LogRow = memo(function LogRow({ log, displayName, onSearch, onSelect }: {
  log: QqLog; displayName?: string; onSearch: (query: string) => void; onSelect: (log: QqLog) => void;
}) {
  const requestId = log.requestId;
  const sign = log.operation === 'sign-http' ? log.details : undefined;
  return <>
    <div className="log-meta">
      <time dateTime={log.time} title={new Date(log.time).toLocaleString()}>{timeLabel(log.time)}</time>
      <Badge tone={log.level === 'ERROR' ? 'bad' : log.level === 'WARN' ? 'warn' : 'neutral'}>{logLevelName(log.level ?? 'INFO')}</Badge>
      <span>{logCategoryName(log.category ?? log.kind)} · {logDirectionName(log.direction)}</span>
      <span title={log.instanceId}>{displayName || log.accountName || (log.instanceId ? '账号实例' : '系统')}
        {!!log.account && <small className="log-account-number">{log.account}</small>}
      </span>
      <span title={String(log.chatId || '')}>{log.chatName || log.chatId || ''}</span>
    </div>
    <div className="log-content">
      <p>{log.summary}
        {sign && <small className="log-code">{signingSummary(sign, log.code)}</small>}
        {log.code && (log.level === 'WARN' || log.level === 'ERROR') && <small className="log-code">{log.code}</small>}
        {log.durationMs != null && <small className="log-code">{log.durationMs} ms</small>}
        {requestId && <button type="button" className="log-request" title={requestId} onClick={() => onSearch(requestId)}>请求 {requestId.slice(0, 8)}</button>}
      </p>
      <div className="log-row-actions">
        <CopyButton text={() => JSON.stringify(log, null, 2)} />
        <button className="small" onClick={() => onSelect(log)}>详情</button>
      </div>
    </div>
  </>;
});

function useFrozen<T>(items: T[], epoch: number) {
  const [snapshot, setSnapshot] = useState<{ items: T[]; epoch: number } | null>(null);
  const paused = snapshot !== null && snapshot.epoch === epoch;
  return { paused, items: paused ? snapshot.items : items, toggle: () => setSnapshot(paused ? null : { items: items.slice(), epoch }) };
}
export function Logs({ live, instances, initialAccount = '' }: { live: LiveData; instances: InstanceStatus[]; initialAccount?: string }) {
  const frozen = useFrozen(live.logs, live.epoch); const [account, setAccount] = useState(initialAccount); const [direction, setDirection] = useState(''); const [kind, setKind] = useState(''); const [search, setSearch] = useState('');
  const [auto, setAuto] = useState(true); const [wrap, setWrap] = useState(true); const [selected, setSelected] = useState<QqLog | null>(null);
  const [level, setLevel] = useState(''); const [category, setCategory] = useState(''); const [view, setView] = useState('all');
  const matches = useMemo(() => createLogSearch(search), [search]);
  const logs = useMemo(() => filterLogs(frozen.items, account, direction, kind, matches, level, category, view),
    [frozen.items, account, direction, kind, matches, level, category, view]);
  const names = useMemo(() => new Map(instances.map(i => [i.id, i.displayName])), [instances]);
  const { directions, kinds } = useMemo(() => {
    const directions = new Set<string>();
    const kinds = new Set<string>();
    for (const log of frozen.items) {
      directions.add(log.direction);
      kinds.add(log.kind);
    }
    return { directions: [...directions], kinds: [...kinds] };
  }, [frozen.items]);
  const getItemKey = useCallback((i: number) => logs[i].eventId ?? i, [logs]);
  const scroller = useRef<HTMLDivElement>(null);
  const virtual = useVirtualizer({ count: logs.length, getScrollElement: () => scroller.current, getItemKey, estimateSize: () => wrap ? 64 : 48, overscan: 8 });
  useLayoutEffect(() => { virtual.measure(); }, [wrap, virtual]);
  useEffect(() => { if (auto && !frozen.paused && logs.length) virtual.scrollToIndex(logs.length - 1, { align: 'end' }); }, [logs.length, logs.at(-1), auto, frozen.paused, virtual]);
  const reset = () => { setAccount(''); setDirection(''); setKind(''); setSearch(''); setLevel(''); setCategory(''); setView('all'); };
  return <><div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>QQ 日志</h1><p>追踪收发消息与账号活动，按需筛选并保存当前视图。</p></div><button onClick={() => exportJsonLines(logs, 'tong-qq-logs.jsonl')} disabled={!logs.length}><Download size={17} />导出当前视图</button></div>
    <StreamHealth live={live} />
    <fieldset className="log-presets"><legend>日志视图</legend><div className="log-preset-options">{[['all', '全部活动'], ['messages', '消息收发'], ['errors', '异常']].map(([value, label]) => <label key={value}><input type="radio" name="log-view" value={value} checked={view === value} onChange={() => setView(value)} /><span>{label}</span></label>)}</div></fieldset>
    <search aria-label="日志筛选" className="toolbar log-filters"><Field label="账号"><select value={account} onChange={e => setAccount(e.target.value)}><option value="">全部账号</option>{instances.map(i => <option key={i.id} value={i.id}>{i.displayName} {i.uin || ''}</option>)}</select></Field><Field label="方向"><select value={direction} onChange={e => setDirection(e.target.value)}><option value="">全部方向</option>{directions.map(d => <option key={d} value={d}>{logDirectionName(d)}</option>)}</select></Field><Field label="类型"><select value={kind} onChange={e => setKind(e.target.value)}><option value="">全部类型</option>{kinds.map(k => <option key={k} value={k}>{logKindName(k)}</option>)}</select></Field><Field label="等级"><select value={level} onChange={e => setLevel(e.target.value)}><option value="">全部等级</option>{['INFO', 'WARN', 'ERROR'].map(l => <option key={l} value={l}>{logLevelName(l)}</option>)}</select></Field><Field label="分类"><select value={category} onChange={e => setCategory(e.target.value)}><option value="">全部分类</option>{['system', 'account', 'login', 'message', 'signing', 'onebot', 'http', 'protocol'].map(c => <option key={c} value={c}>{logCategoryName(c)}</option>)}</select></Field><Field label="搜索日志"><input type="search" autoCorrect="off" autoCapitalize="none" spellCheck={false} value={search} onChange={e => setSearch(e.target.value)} placeholder="消息、账号、错误码、请求 ID" /></Field><button type="button" className="small" onClick={reset}>重置筛选</button></search>
    <div className="log-controls"><button aria-pressed={frozen.paused} onClick={frozen.toggle}>{frozen.paused ? <Play size={16} /> : <Pause size={16} />}{frozen.paused ? '恢复显示' : '暂停显示'}</button><label className="check"><input type="checkbox" checked={auto} onChange={e => setAuto(e.target.checked)} />自动滚动</label><label className="check"><input type="checkbox" checked={wrap} onChange={e => setWrap(e.target.checked)} />自动换行</label><button className="small" disabled={live.logsLoading} onClick={() => void live.reloadLogs()}><RefreshCw size={15} />{live.logsLoading ? '正在读取…' : '重载快照'}</button><span className="count">{logs.length} / {frozen.items.length} 条</span></div>
    {frozen.paused && <Notice>显示已暂停，后台仍在接收。恢复时显示缓冲区内最新日志，最多保留 2000 条。</Notice>}
    <div className={`log-viewport ${wrap ? 'wrap' : 'nowrap'}`} ref={scroller} tabIndex={0} aria-label="QQ 日志列表" onWheel={e => { if (e.deltaY < 0) setAuto(false); }} onTouchStart={() => setAuto(false)} onKeyDown={e => { if (['ArrowUp', 'PageUp', 'Home'].includes(e.key)) setAuto(false); }}>
      {!logs.length ? <Empty title={live.logsLoading ? '正在读取日志…' : live.error ? '日志暂不可用' : '当前没有日志'}>
        {live.error ? '请重载快照重试，恢复后会继续显示日志。' : '等待 QQ 活动，或调整筛选条件。'}
      </Empty> : <div role="list" style={{ height: virtual.getTotalSize(), position: 'relative' }}>
        {virtual.getVirtualItems().map(row => {
          const log = logs[row.index];
          return <div role="listitem" aria-setsize={logs.length} aria-posinset={row.index + 1} data-index={row.index}
            ref={virtual.measureElement} key={row.key} className="log-row"
            style={{ position: 'absolute', top: 0, left: 0, width: '100%', transform: `translateY(${row.start}px)` }}>
            <LogRow log={log} displayName={names.get(log.instanceId)} onSearch={setSearch} onSelect={setSelected} />
          </div>;
        })}
      </div>}
    </div><p className="footnote">重载合并服务端最近 2000 条活动日志；重启前的日志不保留，断线遗漏不保证全部恢复。此页最多保留 2000 条，导出仅包含当前筛选结果。</p>
    {selected && <Modal title="日志详情" wide onClose={() => setSelected(null)}>
      <p>{selected.summary}</p>
      {selected.content && <p className="log-protocol-content"><code>{selected.content}</code></p>}
      <dl className="log-details">
        <dt>时间</dt><dd>{new Date(selected.time).toLocaleString()} ({selected.time})</dd>
        <dt>等级 / 分类</dt><dd>{logLevelName(selected.level ?? 'INFO')} / {logCategoryName(selected.category ?? selected.kind)}</dd>
        <dt>账号</dt><dd>{selected.accountName || selected.instanceId || '系统'} {selected.account || ''}</dd>
        {selected.code && <><dt>错误 / 结果码</dt><dd>{selected.code}</dd></>}
        {selected.operation === 'sign-http' && selected.details && <SigningFields data={selected.details} />}
        {selected.requestId && <><dt>请求 ID</dt><dd><code>{selected.requestId}</code> <button type="button" onClick={() => { setSearch(selected.parentRequestId || selected.requestId!); setSelected(null); }}>查看关联日志</button></dd></>}
        {selected.durationMs != null && <><dt>耗时</dt><dd>{selected.durationMs} ms</dd></>}
      </dl>
      {selected.hint && <Notice>{selected.hint}</Notice>}
      <details><summary>原始结构化数据</summary><JsonView value={selected} /></details>
    </Modal>}
  </>;
}

export function Events({ live, instances }: { live: LiveData; instances: InstanceStatus[] }) {
  const frozen = useFrozen(live.events, live.epoch);
  const [account, setAccount] = useState(''); const [kind, setKind] = useState(''); const [search, setSearch] = useState('');
  const [selected, setSelected] = useState<DiagnosticEvent | null>(null);
  const [cleared, setCleared] = useState<{ epoch: number; after: number } | null>(null);
  const after = cleared?.epoch === live.epoch ? cleared.after : 0;
  const matches = useMemo(() => {
    const term = search.toLowerCase();
    return term && memoizeMatch((e: DiagnosticEvent) => `${e.kind} ${JSON.stringify(e.data)}`.toLowerCase().includes(term));
  }, [search]);
  const filtered = useMemo(() => frozen.items.filter(e => e.sequence > after
    && (!account || e.instanceId === account) && (!kind || e.kind === kind)
    && (!matches || matches(e))).reverse(), [frozen.items, after, account, kind, matches]);
  function clearView() {
    // Local view cutoff only: never mutate the shared buffer or call the backend.
    setCleared({ epoch: live.epoch, after: live.events.at(-1)?.sequence ?? 0 });
    setSelected(null);
  }
  return <><StreamHealth live={live} />
    <div className="toolbar">
      <Field label="事件账号"><select value={account} onChange={e => setAccount(e.target.value)}><option value="">全部账号</option>{instances.map(i => <option key={i.id} value={i.id}>{i.displayName}</option>)}</select></Field>
      <Field label="事件类型"><select value={kind} onChange={e => setKind(e.target.value)}><option value="">全部类型</option>{[...new Set([...frozen.items.map(e => e.kind), ...(kind ? [kind] : [])])].map(k => <option key={k} value={k}>{k}</option>)}</select></Field>
      <Field label="搜索事件"><input type="search" value={search} onChange={e => setSearch(e.target.value)} /></Field>
      <button aria-pressed={frozen.paused} onClick={frozen.toggle}>{frozen.paused ? '恢复显示' : '暂停显示'}</button>
      <button onClick={clearView}>清空视图</button>
      <button onClick={() => exportJsonLines(filtered, 'tong-events.jsonl')} disabled={!filtered.length}>导出事件</button>
    </div>
    <Notice>{cleared && '已清空当前视图，后续新事件继续显示；服务端历史与 QQ 日志保持不变。'}</Notice>
    {frozen.paused && <Notice>显示已暂停。恢复后读取有界缓冲区中的最新事件。</Notice>}
    <div className="events-list">{!filtered.length ? <Empty title="等待事件">执行操作后，可在这里查看调用结果、OneBot 事件和 QQ 日志。</Empty> : filtered.map(event => <button className="event-row" key={event.sequence} onClick={() => setSelected(event)}><span className="event-sequence">#{event.sequence}</span><time>{timeLabel(event.time)}</time><Badge>{event.kind}</Badge><span className="event-preview">{event.log?.summary ?? (event.kind === 'qq_log' && event.data && typeof event.data === 'object' && 'summary' in event.data ? String(event.data.summary) : JSON.stringify(event.data))}</span></button>)}</div>
    <p className="footnote">事件按最新优先显示，最多保留 800 条。清空仅影响本次打开的事件视图。点击记录查看原始数据。</p>
    {selected && <Modal title={`事件 #${selected.sequence}`} wide onClose={() => setSelected(null)}><JsonView value={selected} /></Modal>}
  </>;
}
