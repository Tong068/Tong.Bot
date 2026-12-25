import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Play, Square, Trash2, X } from 'lucide-react';
import { batchPlans, type BatchAction, type Target } from './accountActions';
import { api, ApiError, errorText } from './api';
import { stateName } from './display';
import type { InstanceStatus, NodeStatus } from './types';
import { Modal, Notice, type useOperation } from './ui';

const labels = { start: '上线', stop: '下线', delete: '删除' };
const descriptions = {
  start: '优先用已保存的登录态恢复。需要扫码时，请在「待验证」中打开对应账号的二维码。',
  stop: '将断开连接并取消进行中的登录或验证，保留登录票据和 OneBot 配置。',
  delete: '将停止连接，永久删除这些实例的本机数据、设备、登录票据和关联 OneBot 连接。此操作无法撤销。',
};
type Failure = { instance: InstanceStatus; message: string };
type Report = { action: BatchAction; success: number; failures: Failure[]; skipped: number; pending: number };
type Progress = { action: BatchAction; completed: number; total: number; stopping: boolean };

function BatchConfirm({ action, targets, skipped, onClose, onConfirm }: {
  action: BatchAction; targets: Target[]; skipped: string; onClose: () => void; onConfirm: () => void;
}) {
  const label = labels[action];
  return <Modal title={`批量${label} · ${targets.length} 个实例`} onClose={onClose}>
    <p className={action === 'delete' ? 'danger-text' : ''}>{descriptions[action]}</p>
    {skipped && <p className="muted">将跳过：{skipped}。</p>}
    <ul className="batch-targets" aria-label={`待${label}的实例`} tabIndex={0}>
      {targets.map(({ instance: item, command }) => <li key={item.id}>
        <div><strong>{item.displayName}</strong><small>{item.uin ? `QQ ${item.uin} · ` : ''}{item.id}</small></div>
        <span>{action === 'start' ? (command === 'renew-qr' || !item.hasTickets ? '需扫码' : '恢复登录') : item.transferSuspended ? '迁移已暂停' : stateName(item.state)}</span>
      </li>)}
    </ul>
    <div className="form-actions">
      <button autoFocus ref={button => { if (button) button.autofocus = true; }} onClick={onClose}>取消</button>
      <button className={action === 'delete' ? 'danger' : 'primary'} disabled={!targets.length} onClick={onConfirm}>确认{label}</button>
    </div>
  </Modal>;
}

function BatchReport({ report, dismiss }: { report: Report; dismiss: () => void }) {
  const { action, success, failures, skipped, pending } = report;
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => { ref.current?.scrollIntoView({ block: 'nearest' }); }, [report]);
  return <div ref={ref} className="batch-report">
    <Notice kind={failures.length ? 'error' : pending ? 'warning' : 'success'}>
      <button className="icon-button" aria-label="关闭批量结果" onClick={dismiss}><X size={16} /></button>
      <strong>{action === 'start' ? `已提交 ${success} 个上线请求` : `已${labels[action]} ${success} 个实例`}</strong>
      {skipped > 0 && ` · 跳过 ${skipped} 个`}{pending > 0 && ` · 未执行 ${pending} 个`}
      {failures.length > 0 && ` · 失败 ${failures.length} 个`}
      {action === 'start' && success > 0 && <p>实际登录状态以列表为准。需要扫码或验证时，请切换到「待验证」。</p>}
      {failures.length > 0 && <details open><summary>查看失败原因</summary>
        <ul>{failures.map(({ instance, message }) => <li key={instance.id}>{instance.displayName}（{instance.uin || instance.id}）：{message}</li>)}</ul>
      </details>}
    </Notice>
  </div>;
}

export function AccountBatch({ children, instances, selected, nodes, op, refresh, onFinish }: {
  children: ReactNode; instances: InstanceStatus[]; selected: InstanceStatus[]; nodes: NodeStatus[];
  op: ReturnType<typeof useOperation>; refresh: () => Promise<void>; onFinish: (retry: Set<string>) => void;
}) {
  const [confirm, setConfirm] = useState<BatchAction | null>(null);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [report, setReport] = useState<Report | null>(null);
  const job = useRef<AbortController | null>(null);
  useEffect(() => () => job.current?.abort(), []);
  const plans = useMemo(() => batchPlans(selected, instances, nodes), [selected, instances, nodes]);
  // 列表轮询和实时事件可能改变尚未执行的账号，不能向新目标发出旧命令。
  const allowed = useRef(new Map<string, Target['command']>());
  useLayoutEffect(() => {
    const action = progress?.action ?? confirm;
    if (action) allowed.current = new Map(plans[action].targets.map(t => [t.instance.id, t.command]));
  }, [plans, progress?.action, confirm]);

  const execute = (action: BatchAction) => void op.run(async () => {
    const { targets } = plans[action];
    const controller = new AbortController();
    job.current = controller;
    setConfirm(null); setReport(null);
    const total = targets.length;
    setProgress({ action, completed: 0, total, stopping: false });
    const failures: Failure[] = [];
    const retry = new Set(targets.map(t => t.instance.id));
    let cursor = 0, success = 0, skipped = selected.length - total;
    async function worker() {
      while (!controller.signal.aborted && cursor < total) {
        const { instance, command } = targets[cursor++];
        const id = instance.id;
        try {
          if (allowed.current.get(id) !== command) { skipped++; continue; }
          if (command === 'delete') await api.deleteInstance(id);
          else await api.command(id, command);
          success++;
          retry.delete(id);
        } catch (cause) {
          failures.push({ instance, message: errorText(cause) });
          if (cause instanceof ApiError && cause.status === 401) controller.abort();
        } finally {
          setProgress(p => p && { ...p, completed: p.completed + 1 });
        }
      }
    }
    try {
      await Promise.all(Array.from({ length: Math.min(4, total) }, worker));
      setReport({ action, success, skipped, pending: total - cursor, failures });
      onFinish(retry);
      await refresh();
    } finally {
      job.current = null;
      setProgress(null);
    }
  });

  return <>
    {report && <BatchReport report={report} dismiss={() => setReport(null)} />}
    {progress ? <div className="account-batch" role="status">
      <strong>{progress.stopping ? '正在收尾' : `正在${labels[progress.action]}`} {progress.completed} / {progress.total}</strong>
      <progress value={progress.completed} max={progress.total} aria-label="批量操作进度" />
      <button disabled={progress.stopping || progress.completed === progress.total} onClick={() => {
        job.current?.abort(); setProgress({ ...progress, stopping: true });
      }}>取消剩余</button>
    </div> : children && <div className="account-batch" role="group" aria-label="批量操作" data-selected={selected.length > 0}>
      <div className="batch-selection">{children}</div>
      <div className="batch-buttons">
        <button disabled={op.busy || !plans.start.targets.length} title={plans.start.skipped || undefined} onClick={() => setConfirm('start')}><Play size={15} />上线所选</button>
        <button disabled={op.busy || !plans.stop.targets.length} title={plans.stop.skipped || undefined} onClick={() => setConfirm('stop')}><Square size={14} />下线所选</button>
        <button disabled={op.busy || !selected.length} className="danger-text" onClick={() => setConfirm('delete')}><Trash2 size={15} />删除所选</button>
      </div>
      {selected.length > 0 && !plans.start.targets.length && selected.some(item => !item.online) && <small>无法批量上线：{plans.start.skipped}。</small>}
    </div>}
    {confirm && <BatchConfirm action={confirm} {...plans[confirm]} onClose={() => setConfirm(null)} onConfirm={() => execute(confirm)} />}
  </>;
}
