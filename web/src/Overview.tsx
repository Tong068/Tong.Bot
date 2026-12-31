import { Activity, Cable, ShieldCheck, Users, Plus, TerminalSquare } from 'lucide-react';
import { statusError } from './api';
import { stateName } from './display';
import { SignHealth } from './Health';
import { nodeAvailable } from './nodeStatus';
import { pageLink } from './navigation';
import { CONNECTION_KINDS, connectionAddress } from './connectionModel';
import { Badge, Empty, timeLabel } from './ui';
import { logDirectionName } from './display';
import type { LiveData } from './LogViewer';
import type { ConnectionView, InstanceStatus, SignStatus } from './types';
import type { ComponentProps } from 'react';
import { useLiveSelector, type LiveState, type LiveStore } from './stream';

const overviewLive = ({ logs, status, error, gap }: LiveState) => ({ logs, status, error, gap });
export function LiveOverview({ store, ...props }: Omit<ComponentProps<typeof Overview>, 'live'> & { store: LiveStore }) {
  const live = useLiveSelector(store, overviewLive);
  return <Overview {...props} live={live} />;
}

export function overviewCounts(instances: InstanceStatus[] | null, connections: ConnectionView[] | null) {
  return {
    online: instances?.filter(i => i.online).length,
    enabled: connections?.filter(c => c.enabled).length,
    available: connections?.filter(c => c.enabled && c.status && nodeAvailable(c.status)).length,
  };
}
export function Overview({ instances, connections, sign, signError, live, accountsError = '', connectionsError = '' }: {
  instances: InstanceStatus[] | null; connections: ConnectionView[] | null; sign: SignStatus | null; signError: string; live: Pick<LiveData, 'logs' | 'status' | 'error' | 'gap'>; accountsError?: string; connectionsError?: string;
}) {
  const counts = overviewCounts(instances, connections);
  const alerts = [
    ...(instances ?? []).filter(i => i.error).map(i => ({ id: `i:${i.id}`, name: i.displayName, text: statusError(i.error!, i.signingRejection), href: pageLink('accounts', i.id) })),
    ...(connections ?? []).filter(c => c.status?.error).map(c => ({ id: `c:${c.id}`, name: c.name, text: statusError(c.status!.error!), href: pageLink('nodes', c.instanceId) })),
    ...(live.error || live.gap ? [{ id: 'stream', name: '事件流', text: live.error || live.gap, href: pageLink('logs') }] : []),
  ];
  return <>
    <div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>运行概览</h1><p>账号、连接与最近活动</p></div><a className="button primary" href="#accounts"><Plus size={16} />管理账号</a></div>
    <div className="summary-grid">
      <a className="summary-item" href="#accounts"><Users size={19} /><div><span>在线账号</span><strong>{counts.online ?? '—'}<small> / {instances?.length ?? '—'}</small></strong></div></a>
      <a className="summary-item" href="#nodes"><Cable size={19} /><div><span>可用连接</span><strong>{counts.available ?? '—'}<small> / {connections?.length ?? '—'}</small></strong></div><small>{counts.enabled ?? '—'} 个启用</small></a>
      <div className="summary-item"><ShieldCheck size={19} /><div><span>签名服务</span><strong className="summary-label">{!sign ? '正在读取' : !sign.configured ? '未配置' : sign.state === 'checking' ? '检测中' : sign.healthy ? '健康' : '异常'}</strong></div></div>
      <div className="summary-item"><Activity size={19} /><div><span>实时事件流</span><strong className="summary-label">{{ live: '已连接', connecting: '连接中', reconnecting: '重连中', closed: '已断开' }[live.status]}</strong></div></div>
    </div>
    <div className="overview-grid">
      <section className="panel overview-accounts"><div className="panel-title"><h2>账号状态</h2><a href="#accounts">全部账号</a></div>
        {instances === null ? <p className="muted">{accountsError ? '账号数据暂不可用，请重试。' : '正在读取账号…'}</p> : !instances.length ? <Empty title="还没有账号"><a href="#accounts">创建第一个实例</a>，登录后即可配置连接。</Empty> : <div className="compact-list">{instances.slice(0, 5).map(i => <a className="compact-row" key={i.id} href={pageLink('accounts', i.id)}><span className="account-avatar">{(i.nickname || i.displayName).slice(0, 1)}</span><span className="row-identity"><strong>{i.displayName}</strong><small>{i.uin || '未绑定 QQ'} · {i.device.name}</small></span><Badge tone={i.online ? 'good' : i.error ? 'bad' : 'neutral'}>{stateName(i.state)}</Badge><span className="overview-secondary">{i.oneBotState}</span></a>)}</div>}
      </section>
      <section className="panel overview-connections"><div className="panel-title"><h2>OneBot 连接</h2><a href="#nodes">管理连接</a></div>
        {connections === null ? <p className="muted">{connectionsError ? '连接数据暂不可用，请重试。' : '正在读取连接…'}</p> : !connections.length ? <Empty title="尚未配置连接"><a href="#nodes">添加 HTTP 或 WebSocket 连接</a></Empty> : <div className="compact-list">{connections.slice(0, 5).map(c => <a className="compact-row" key={c.id} href={pageLink('nodes', c.instanceId)}><span className="row-identity"><strong>{c.name}<small className="inline-meta">{CONNECTION_KINDS.find(k => k.kind === c.kind)?.title}</small></strong><small className="truncate">{connectionAddress(c)}</small></span><Badge tone={c.status?.state === 'error' ? 'bad' : c.enabled && c.status && nodeAvailable(c.status) ? 'good' : 'neutral'}>{c.enabled ? stateName(c.status?.state ?? '未报告') : '已停用'}</Badge></a>)}</div>}
      </section>
      <section className="panel overview-logs"><div className="panel-title"><h2>最近日志</h2><a href="#logs">查看日志</a></div>
        {!live.logs.length ? <Empty title="等待账号活动">最近收发消息和账号活动会显示在这里。</Empty> : <div className="recent-logs">{live.logs.slice(-10).reverse().map((log, index) => <a key={`${log.time}-${index}`} href={pageLink('logs', log.instanceId)}><time>{timeLabel(log.time)}</time><span className="muted">{logDirectionName(log.direction)}</span><span className="recent-account">{instances?.find(i => i.id === log.instanceId)?.displayName ?? log.instanceId}</span><span className={log.details?.diagnosticCode === 'SIGNING_STORE_ERROR' ? undefined : 'truncate'}>{log.summary}</span></a>)}</div>}
      </section>
      <div className="overview-aside"><SignHealth status={sign} error={signError} /><section className="panel"><div className="panel-title"><h2>当前异常</h2><Badge tone={alerts.length ? 'warn' : 'neutral'}>{alerts.length}</Badge></div>{alerts.length ? <div className="alert-list">{alerts.map(a => <a key={a.id} href={a.href}><strong>{a.name}</strong><span>{a.text}</span></a>)}</div> : <p className="muted">{instances === null || connections === null ? '等待状态数据' : '账号与连接未报告异常'}</p>}</section><a className="quick-link" href="#debug"><TerminalSquare size={17} />打开调试工作台</a></div>
    </div>
  </>;
}
