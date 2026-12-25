// Adapted from SnowLuma. Copyright (C) 2026 SnowLumaDevs. See web/licenses/SnowLuma-LICENSE.txt.
// LiveActivity — the merged live SSE of OneBot events + action calls across all
// accounts. Extracted from the debug page so it can stand alone as a console
// tab. Filter by kind, keyword-search, pause, clear, and export the buffer as
// JSON. Rows expand to a JsonTree of the full payload.
import { memo, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { timeLabel } from '@/display';
import { memoizeMatch } from '@/logFilter';
import { motion } from 'motion/react';
import {
    Activity,
    ChevronRight,
    Download,
    Pause,
    Play,
    RadioTower,
    Search,
    Trash2,
} from 'lucide-react';
import { JsonTree } from '@/tong/components/ui/json-tree';
import { Segmented } from '@/tong/components/debug/segmented';
import { useApi } from '@/tong/lib/api';
import { cn, downloadBlob } from '@/tong/lib/utils';
import { redPacketActionVisible } from '@/tong/lib/red-packets';
import type { DebugStreamMessage } from '@/tong/types';

const STREAM_CAP = 300;
const cardCls =
    'rounded-2xl border border-border/60 bg-card/80 shadow-[0_1px_2px_rgb(0_0_0/0.04),0_8px_24px_-12px_rgb(0_0_0/0.10)] backdrop-blur-sm';

interface StreamRow {
    id: number;
    at: number;
    msg: Extract<DebugStreamMessage, { kind: 'event' | 'action' | 'dropped' }>;
}

function IconBtn({
    onClick,
    title,
    children,
}: {
    onClick: () => void;
    title: string;
    children: ReactNode;
}) {
    return (
        <button
            type="button"
            onClick={onClick}
            title={title}
            aria-label={title}
            className="flex h-8 w-8 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
        >
            {children}
        </button>
    );
}

function StatusPill({
    status,
    paused,
}: {
    status: 'open' | 'reconnecting' | 'closed';
    paused?: boolean;
}) {
    // A deliberate pause reads as "已暂停", distinct from an unwanted disconnect.
    const map = paused
        ? { dot: 'bg-muted-foreground/50', label: '已暂停', glow: '' }
        : {
              open: {
                  dot: 'bg-emerald-500',
                  label: '已连接',
                  glow: 'shadow-[0_0_0_3px_rgb(16_185_129/0.15)]',
              },
              reconnecting: {
                  dot: 'bg-amber-500',
                  label: '重连中',
                  glow: 'shadow-[0_0_0_3px_rgb(245_158_11/0.15)]',
              },
              closed: { dot: 'bg-muted-foreground/50', label: '未连接', glow: '' },
          }[status];
    return (
        <div className="inline-flex items-center gap-2 rounded-full border border-border/60 bg-card/70 px-3 py-1.5 text-xs font-medium backdrop-blur-sm">
            <span className={cn('h-2 w-2 rounded-full', map.dot, map.glow)} />
            <span className="text-muted-foreground">{map.label}</span>
        </div>
    );
}

function rowLabel(msg: Extract<DebugStreamMessage, { kind: 'event' | 'action' }>): {
    label: string;
    detail: unknown;
    isAction: boolean;
    ok: boolean;
} {
    if (msg.kind === 'event') {
        const e = msg.event as Record<string, unknown>;
        return {
            label: `${e.post_type ?? 'event'}${e.message_type ? `.${e.message_type}` : e.notice_type ? `.${e.notice_type}` : ''}`,
            detail: e,
            isAction: false,
            ok: true,
        };
    }

    // action
    return {
        label: msg.action,
        detail: { params: msg.params, response: msg.response },
        isAction: true,
        ok: (msg.response as { status?: string }).status === 'ok',
    };
}

const StreamRowItem = memo(function StreamRowItem({ row, open, toggle }: { row: StreamRow; open: boolean; toggle: (id: number) => void }) {
    const { msg } = row;
    const time = timeLabel(row.at);

    if (msg.kind === 'dropped') {
        return (
            <div className="px-2 py-1.5 text-xs text-amber-600 dark:text-amber-400">
                因客户端过慢丢弃了 {msg.count} 条
            </div>
        );
    }

    const { label, detail, isAction, ok } = rowLabel(msg);
    return (
        <div className="group rounded-xl transition-colors hover:bg-muted/40">
            <button
                type="button"
                aria-expanded={open}
                className="flex w-full items-center gap-2.5 px-2.5 py-2 text-left text-[13px]"
                onClick={() => toggle(row.id)}
            >
                <ChevronRight
                    className={cn(
                        'h-3.5 w-3.5 shrink-0 text-muted-foreground/60 transition-transform',
                        open && 'rotate-90',
                    )}
                />
                <span className="shrink-0 font-mono text-meta text-muted-foreground tabular-nums">
                    {time}
                </span>
                <span
                    className={cn(
                        'shrink-0 rounded-md px-1.5 py-0.5 text-micro font-semibold',
                        isAction ? 'bg-primary/12 text-primary' : 'bg-muted text-muted-foreground',
                    )}
                >
                    {isAction ? '调用' : '事件'}
                </span>
                <span className="shrink-0 font-mono text-meta text-muted-foreground/80">
                    {msg.uin}
                </span>
                <span className="min-w-0 flex-1 truncate font-mono text-foreground/90">
                    {label}
                </span>
                {msg.kind === 'action' && (
                    <span
                        className={cn(
                            'shrink-0 text-meta tabular-nums',
                            ok ? 'text-success' : 'text-destructive',
                        )}
                    >
                        {ok ? 'ok' : 'failed'} · {msg.ms}ms
                    </span>
                )}
            </button>
            {open && (
                <div className="mx-2.5 mb-2">
                    <JsonTree data={detail} maxHeight="18rem" />
                </div>
            )}
        </div>
    );
});

function ActivityRows({ rows, expanded, toggle }: { rows: StreamRow[]; expanded: Set<number>; toggle: (id: number) => void }) {
    const scroller = useRef<HTMLDivElement>(null);
    const key = useCallback((index: number) => rows[index].id, [rows]);
    const windowed = rows.length > 40;
    const virtual = useVirtualizer({ count: rows.length, getScrollElement: () => scroller.current, getItemKey: key, estimateSize: () => 40, overscan: 6, enabled: windowed });
    return <div ref={scroller} className="relative overflow-auto" style={{ height: 'min(28rem, 65vh)' }} tabIndex={0} aria-label="实时活动列表">
        {!windowed ? <div role="list">{rows.map(row => <div key={row.id} role="listitem"><StreamRowItem row={row} open={expanded.has(row.id)} toggle={toggle} /></div>)}</div> : <div role="list" style={{ height: virtual.getTotalSize(), position: 'relative' }}>
            {virtual.getVirtualItems().map(item => {
                const row = rows[item.index];
                return <div key={item.key} data-index={item.index} ref={virtual.measureElement} role="listitem" aria-setsize={rows.length} aria-posinset={item.index + 1}
                    style={{ position: 'absolute', top: 0, left: 0, width: '100%', transform: `translateY(${item.start}px)` }}>
                    <StreamRowItem row={row} open={expanded.has(row.id)} toggle={toggle} />
                </div>;
            })}
        </div>}
    </div>;
}

export function LiveActivity({ active = true, redPacketsAvailable = false }: { active?: boolean; redPacketsAvailable?: boolean }) {
    const api = useApi();
    const [rows, setRows] = useState<StreamRow[]>([]);
    const [paused, setPaused] = useState(false);
    const [status, setStatus] = useState<'open' | 'reconnecting' | 'closed'>('closed');
    const [kindFilter, setKindFilter] = useState<'all' | 'event' | 'action'>('all');
    const [query, setQuery] = useState('');
    const idRef = useRef(0);
    const buffer = useRef<StreamRow[]>([]);
    const visibleRef = useRef(false);
    const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    const [expanded, setExpanded] = useState<Set<number>>(() => new Set());
    const toggle = useCallback((id: number) => setExpanded(current => {
        const next = new Set(current);
        if (next.has(id)) next.delete(id); else next.add(id);
        return next;
    }), []);
    const publish = useCallback(() => {
        clearTimeout(timer.current); timer.current = undefined;
        if (!visibleRef.current) return;
        const snapshot = buffer.current.slice();
        setRows(snapshot);
        setExpanded(current => {
            if (!current.size) return current;
            const retained = new Set(snapshot.map(row => row.id));
            return [...current].every(id => retained.has(id)) ? current : new Set([...current].filter(id => retained.has(id)));
        });
    }, []);
    useEffect(() => {
        const changed = () => {
            visibleRef.current = active && document.visibilityState !== 'hidden';
            clearTimeout(timer.current); timer.current = undefined;
            if (visibleRef.current) publish();
        };
        changed();
        document.addEventListener('visibilitychange', changed);
        return () => { visibleRef.current = false; clearTimeout(timer.current); timer.current = undefined; document.removeEventListener('visibilitychange', changed); };
    }, [active, publish]);

    // Pausing truly drops the live fetch stream instead of connecting-and-discarding:
    // `paused` is an effect dependency, so it closes the stream on pause and
    // reopens it on resume. (The always-on-across-tabs behaviour is intentional —
    // debug-page keeps this mounted so actions fired from other tabs still land in
    // the feed — so only an explicit pause severs the connection.)
    useEffect(() => {
        if (paused) {
            return;
        }

        let stopped = false;
        const off = api.debug.stream(
            (m) => {
                if (stopped || m.kind === 'ready') {
                    return;
                }

                // Retain events across tabs without updating a hidden React tree.
                buffer.current.unshift({ id: idRef.current++, at: Date.now(), msg: m });
                if (buffer.current.length > STREAM_CAP) buffer.current.pop();
                if (visibleRef.current && timer.current === undefined) timer.current = setTimeout(publish, 100);
            },
            (s) => { if (!stopped) setStatus(s); },
        );
        return () => { stopped = true; off(); publish(); };
    }, [paused, api, publish]);

    // 没有搜索词时不生成 JSON 副本；同一轮搜索只处理新到达的记录。
    const matches = useMemo(() => {
        const q = query.trim().toLowerCase();
        if (!q) return null;
        return memoizeMatch((row: StreamRow) => {
            if (row.msg.kind === 'dropped') return false;
            const { label } = rowLabel(row.msg);
            return label.toLowerCase().includes(q) || row.msg.uin.includes(q)
                || JSON.stringify(row.msg).toLowerCase().includes(q);
        });
    }, [query]);
    const visible = useMemo(() => {
        return rows.filter((r) => {
            if (
                r.msg.kind === 'action' &&
                !redPacketActionVisible(r.msg.action, redPacketsAvailable)
            ) {
                return false;
            }

            if (kindFilter !== 'all' && r.msg.kind !== kindFilter) {
                return false;
            }

            return !matches || matches(r);
        });
    }, [rows, kindFilter, matches, redPacketsAvailable]);

    const exportJson = () => {
        downloadBlob(
            new Blob(
                [
                    JSON.stringify(
                        visible.map((r) => ({ at: r.at, ...r.msg })),
                        null,
                        2,
                    ),
                ],
                { type: 'application/json' },
            ),
            `debug-activity-${visible.length}.json`,
        );
    };

    if (!active) return null;

    return (
        <motion.section
            initial={{ opacity: 0, y: 10 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.35 }}
            className={cn(cardCls, 'flex min-h-[28rem] flex-col p-6')}
        >
            <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-center gap-2.5">
                    <RadioTower className="h-[18px] w-[18px] text-primary" />
                    <h2 className="text-[15px] font-semibold tracking-tight">实时活动</h2>
                    <span className="text-xs text-muted-foreground tabular-nums">
                        {visible.length}
                    </span>
                    <StatusPill status={status} paused={paused} />
                </div>
                <div className="flex items-center gap-2">
                    <Segmented
                        value={kindFilter}
                        onChange={setKindFilter}
                        options={[
                            { value: 'all', label: '全部' },
                            { value: 'event', label: '事件' },
                            { value: 'action', label: '调用' },
                        ]}
                    />
                    <IconBtn onClick={() => setPaused((v) => !v)} title={paused ? '继续' : '暂停'}>
                        {paused ? (
                            <Play className="optical-forward h-4 w-4" />
                        ) : (
                            <Pause className="h-4 w-4" />
                        )}
                    </IconBtn>
                    <IconBtn onClick={exportJson} title="导出 JSON">
                        <Download className="h-4 w-4" />
                    </IconBtn>
                    <IconBtn onClick={() => { buffer.current = []; setExpanded(new Set()); publish(); }} title="清空">
                        <Trash2 className="h-4 w-4" />
                    </IconBtn>
                </div>
            </div>

            <div className="mt-3 flex items-center gap-2 rounded-lg border border-border/60 px-2.5 py-1.5">
                <Search className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                <input
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    placeholder="搜索类型 / 账号 / 内容…"
                    className="min-w-0 flex-1 bg-transparent text-sm outline-none placeholder:text-muted-foreground"
                />
            </div>

            <div className="mt-3 flex flex-1 flex-col gap-1 overflow-auto">
                {visible.length === 0 ? (
                    <div className="flex flex-1 flex-col items-center justify-center gap-3 py-12 text-center">
                        <div className="flex h-14 w-14 items-center justify-center rounded-2xl bg-muted/60">
                            <Activity className="h-6 w-6 text-muted-foreground/70" />
                        </div>
                        <p className="text-sm text-muted-foreground">
                            {paused
                                ? '已暂停'
                                : query || kindFilter !== 'all'
                                  ? '无匹配'
                                  : '等待事件…'}
                        </p>
                    </div>
                ) : (
                    <ActivityRows rows={visible} expanded={expanded} toggle={toggle} />
                )}
            </div>
        </motion.section>
    );
}
