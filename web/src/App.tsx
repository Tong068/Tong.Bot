import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import { api, errorText, setCsrf } from './api';
import { Accounts } from './Accounts';
const Debug = lazy(() => import('./Debug').then(module => ({ default: module.Debug })));
import { Connections } from './Connections';
import { Logs } from './LogViewer';
import { Overview } from './Overview';
import { useLive } from './stream';
import { instanceOneBotStatus } from './nodeStatus';
import { Modal, Notice, useOperation } from './ui';
import { useResource } from './workspaceData';
import { readRoute } from './navigation';
import { AppearanceProvider } from './appearance';
import { NavigationProvider } from './tong/contexts/NavigationContext';
import { Login } from './Auth';
import { Settings } from './Settings';
import { MainLayout, NAV_ITEMS } from './tong/components/layout/main-layout';
import type { Session } from './types';
export { SignHealth } from './Health';

export function App() { return <AppearanceProvider><NavigationProvider><AuthBoundary /></NavigationProvider></AppearanceProvider>; }
function AuthBoundary() {
  const [session, setSession] = useState<Session | null>(null); const [error, setError] = useState('');
  const check = useCallback(async () => { try { const result = await api.session(); setCsrf(result.csrf); setSession(result); setError(''); } catch (e) { setError(errorText(e)); } }, []);
  useEffect(() => { void check(); const expired = () => { setCsrf(); setSession({ authenticated: false }); setError('管理会话已结束，请重新登录。'); }; window.addEventListener('tong:unauthorized', expired); return () => window.removeEventListener('tong:unauthorized', expired); }, [check]);
  const login = (data: { csrf: string; username: string }) => { setCsrf(data.csrf); setSession({ ...data, authenticated: true }); setError(''); };
  if (!session) return <main className="boot"><div className="brand-symbol">T</div><h1>Tong 管理控制台</h1><Notice kind="error">{error}</Notice>{error ? <button onClick={() => void check()}>重新连接</button> : <p>正在检查管理会话…</p>}</main>;
  if (!session.authenticated) return <Login onLogin={login} error={error} initialized={session.initialized} />;
  return <Workspace username={session.username ?? '管理员'} onLogout={() => { setCsrf(); setSession({ authenticated: false }); }} />;
}
function Workspace({ username, onLogout }: { username: string; onLogout: () => void }) {
  const [route, setRoute] = useState(readRoute);
  const [logout, setLogout] = useState(false);
  const accounts = useResource(api.instances);
  const connections = useResource(api.connections);
  const sign = useResource(api.signStatus);
  const live = useLive();
  const op = useOperation();
  const page = route.page;
  const nodes = (connections.data ?? []).flatMap(c => c.status ? [c.status] : []);
  const instances = (accounts.data ?? []).map(instance => {
    const status = instanceOneBotStatus(instance.id, nodes);
    return { ...instance, signConfigured: sign.data?.configured, signState: sign.data?.state, signHealthy: (sign.data?.healthy ?? false) && !!sign.data?.profiles.find(p => p.profile === instance.profile)?.available, oneBotAvailable: status.available, oneBotState: connections.data === null ? '未报告' : status.state };
  });
  useEffect(() => {
    const changed = () => { setRoute(readRoute()); };
    window.addEventListener('hashchange', changed);
    return () => window.removeEventListener('hashchange', changed);
  }, []);
  useEffect(() => { document.title = `${NAV_ITEMS.find(n => n.id === page)?.title} · Tong`; }, [page]);
  return <><MainLayout page={page} username={username} live={live.status} accountCount={accounts.data?.length} onLogout={() => setLogout(true)}>
      <Notice kind="error">{accounts.error && <>账号读取失败：{accounts.error}。{accounts.data !== null && '正在显示上次数据。'} <button className="small" onClick={() => void accounts.refresh()}>重试账号</button></>}</Notice>
      {page !== 'nodes' && <Notice kind="error">{connections.error && <>连接读取失败：{connections.error}。{connections.data !== null && '正在显示上次数据。'} <button className="small" onClick={() => void connections.refresh()}>重试连接</button></>}</Notice>}
      {page !== 'settings' && sign.data && !sign.data.configured && <Notice kind="warning">尚未配置签名服务。<a href="#settings">前往系统设置</a>，填写签名 API 后即可启动账号。</Notice>}
      {page === 'settings' && <Settings username={username} onPasswordChanged={onLogout} onSignSaved={() => void sign.refresh()} />}
      {page === 'overview' && <Overview instances={accounts.data === null ? null : instances} connections={connections.data} accountsError={accounts.error} connectionsError={connections.error} sign={sign.data} signError={sign.error} live={live} />}
      {page === 'accounts' && <Accounts key={route.account} initialAccount={route.account} sign={sign.data} instances={instances} nodes={nodes} loading={accounts.loading} unavailable={accounts.data === null} refresh={async () => { await Promise.all([accounts.refresh(), connections.refresh()]); }} />}
      {page === 'nodes' && <Connections key={route.account} initialAccount={route.account} instances={instances} resource={connections} />}
      {page === 'debug' && <Suspense fallback={<p role="status">正在加载调试工作台…</p>}><Debug instances={instances} live={live} /></Suspense>}
      {page === 'logs' && <Logs key={route.account} initialAccount={route.account} instances={instances} live={live} />}
    </MainLayout>
    {logout && <Modal title="退出管理登录" onClose={() => setLogout(false)}><p>退出此浏览器的管理会话。QQ 实例继续运行。</p><Notice kind="error">{op.error}</Notice><div className="form-actions"><button autoFocus onClick={() => setLogout(false)}>取消</button><button className="primary" disabled={op.busy} onClick={() => void op.run(async () => { await api.logout(); onLogout(); })}>{op.busy ? '正在退出…' : '退出登录'}</button></div></Modal>}
  </>;
}
