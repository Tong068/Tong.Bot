import { lazy, Suspense, useEffect, useMemo, useState } from 'react';
import { MotionConfig } from 'motion/react';
import { api } from './api';
import { useLiveStore, useLiveSelector, type LiveState } from './stream';
import { connectionNodes, instanceOneBotStatus } from './nodeStatus';
import { Modal, Notice, useOperation } from './ui';
import { useResource } from './workspaceData';
import { useSignQuota } from './signQuota';
import { readRoute } from './navigation';
import { NavigationProvider } from './tong/contexts/NavigationContext';
import { MainLayout, NAV_ITEMS } from './tong/components/layout/main-layout';

const Accounts = lazy(() => import('./Accounts').then(module => ({ default: module.Accounts })));
const Connections = lazy(() => import('./Connections').then(module => ({ default: module.Connections })));
const Overview = lazy(() => import('./Overview').then(module => ({ default: module.LiveOverview })));
const Logs = lazy(() => import('./LogViewer').then(module => ({ default: module.LiveLogs })));
const Settings = lazy(() => import('./Settings').then(module => ({ default: module.Settings })));
const Debug = lazy(() => import('./Debug').then(module => ({ default: module.Debug })));
const selectStatus = (state: LiveState) => state.status;

export function Workspace(props: { username: string; onLogout: () => void }) {
  return <MotionConfig reducedMotion="user"><NavigationProvider><WorkspaceContent {...props} /></NavigationProvider></MotionConfig>;
}
function WorkspaceContent({ username, onLogout }: { username: string; onLogout: () => void }) {
  const [route, setRoute] = useState(readRoute);
  const [logout, setLogout] = useState(false);
  const accounts = useResource(api.instances);
  const connections = useResource(api.connections);
  const sign = useResource(api.signStatus);
  const quota = useSignQuota();
  const { load: loadQuota } = quota;
  const liveStore = useLiveStore();
  const liveStatus = useLiveSelector(liveStore, selectStatus);
  useEffect(() => liveStore.subscribeAccounts(() => {
    if (document.visibilityState !== 'hidden') void accounts.refresh(true);
  }), [liveStore, accounts.refresh]);
  const op = useOperation();
  const page = route.page;
  useEffect(() => {
    if (page === 'overview' && sign.data?.configured) loadQuota();
  }, [page, sign.data?.configured, loadQuota]);
  const nodes = useMemo(() => connectionNodes(connections.data ?? []), [connections.data]);
  const instances = useMemo(() => (accounts.data ?? []).map(instance => {
    const status = instanceOneBotStatus(instance.id, nodes);
    return { ...instance, signConfigured: sign.data?.configured, signState: sign.data?.state, signHealthy: (sign.data?.healthy ?? false) && !!sign.data?.profiles.find(p => p.profile === instance.profile)?.available, oneBotAvailable: status.available, oneBotState: connections.data === null ? '未报告' : status.state };
  }), [accounts.data, connections.data, sign.data, nodes]);
  useEffect(() => {
    const changed = () => { setRoute(readRoute()); };
    window.addEventListener('hashchange', changed);
    return () => window.removeEventListener('hashchange', changed);
  }, []);
  useEffect(() => { document.title = `${NAV_ITEMS.find(n => n.id === page)?.title} · Tong`; }, [page]);
  return <><MainLayout page={page} username={username} live={liveStatus} accountCount={accounts.data?.length} onLogout={() => setLogout(true)}>
      <Notice kind="error">{accounts.error && <>账号读取失败：{accounts.error}。{accounts.data !== null && '正在显示上次数据。'} <button className="small" onClick={() => void accounts.refresh()}>重试账号</button></>}</Notice>
      {page !== 'nodes' && <Notice kind="error">{connections.error && <>连接读取失败：{connections.error}。{connections.data !== null && '正在显示上次数据。'} <button className="small" onClick={() => void connections.refresh()}>重试连接</button></>}</Notice>}
      {page !== 'settings' && sign.data && !sign.data.configured && <Notice kind="warning">尚未配置签名服务。<a href="#settings">前往系统设置</a>，填写签名 API 后即可启动账号。</Notice>}
      <Suspense fallback={<p role="status">正在加载页面…</p>}>
      {page === 'settings' && <Settings username={username} onPasswordChanged={onLogout} onSignSaved={() => void sign.refresh(true)} quota={quota} />}
      {page === 'overview' && <Overview instances={accounts.data === null ? null : instances} connections={connections.data} accountsError={accounts.error} connectionsError={connections.error} sign={sign.data && { ...sign.data, quota: quota.loading || quota.error ? null : quota.data?.quota }} signError={sign.error} store={liveStore} />}
      {page === 'accounts' && <Accounts key={route.account} initialAccount={route.account} sign={sign.data} instances={instances} nodes={nodes} loading={accounts.loading} unavailable={accounts.data === null} refresh={async () => { await Promise.all([accounts.refresh(true), connections.refresh()]); }} />}
      {page === 'nodes' && <Connections key={route.account} initialAccount={route.account} instances={instances} resource={connections} />}
      {page === 'debug' && <Debug instances={instances} />}
      {page === 'logs' && <Logs key={route.account} initialAccount={route.account} instances={instances} store={liveStore} />}
      </Suspense>
    </MainLayout>
    {logout && <Modal title="退出管理登录" onClose={() => setLogout(false)}><p>退出此浏览器的管理会话。QQ 实例继续运行。</p><Notice kind="error">{op.error}</Notice><div className="form-actions"><button autoFocus onClick={() => setLogout(false)}>取消</button><button className="primary" disabled={op.busy} onClick={() => void op.run(async () => { await api.logout(); onLogout(); })}>{op.busy ? '正在退出…' : '退出登录'}</button></div></Modal>}
  </>;
}
