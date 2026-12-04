import { useCallback, useEffect, useRef, useState } from 'react';
import { Activity, Cable, LogOut, Menu, Radio, ShieldCheck, TerminalSquare, Users } from 'lucide-react';
import { api, errorText, setCsrf, statusError } from './api';
import { Accounts, signMissing } from './Accounts';
import { Debug } from './Debug';
import { Connections } from './Connections';
import { Logs } from './LogViewer';
import { useLive } from './stream';
import { instanceOneBotStatus } from './nodeStatus';
import { Badge, Field, Modal, Notice, useOperation } from './ui';
import type { InstanceStatus, NodeStatus, Session, SignStatus } from './types';

type Page = 'accounts' | 'debug' | 'logs' | 'nodes';
const nav = [{ id: 'accounts', title: '账号与实例', icon: Users }, { id: 'debug', title: '调试工作台', icon: TerminalSquare }, { id: 'logs', title: 'QQ 日志', icon: Activity }, { id: 'nodes', title: 'OneBot 连接', icon: Cable }] as const;
function route(): Page { const value = location.hash.slice(1); if (value === 'connections') return 'nodes'; return nav.some(n => n.id === value) ? value as Page : 'accounts'; }
function ThemeSelect() {
  const [theme, setTheme] = useState(() => { try { const saved = localStorage.getItem('tong.theme'); return saved === 'light' || saved === 'dark' ? saved : 'system'; } catch { return 'system'; } });
  useEffect(() => { document.documentElement.dataset.theme = theme; try { localStorage.setItem('tong.theme', theme); } catch { /* Private modes may deny preference storage. */ } }, [theme]);
  return <Field label="外观"><select value={theme} onChange={e => setTheme(e.target.value)}><option value="system">跟随系统</option><option value="light">浅色</option><option value="dark">深色</option></select></Field>;
}
export function App() {
  const [session, setSession] = useState<Session | null>(null); const [error, setError] = useState('');
  const check = useCallback(async () => { try { const result = await api.session(); setCsrf(result.csrf); setSession(result); setError(''); } catch (e) { setError(errorText(e)); } }, []);
  useEffect(() => { void check(); const expired = () => { setCsrf(); setSession({ authenticated: false }); setError('管理会话已结束，请重新登录。'); }; window.addEventListener('tong:unauthorized', expired); return () => window.removeEventListener('tong:unauthorized', expired); }, [check]);
  const login = (data: { csrf: string; username: string }) => { setCsrf(data.csrf); setSession({ ...data, authenticated: true }); setError(''); };
  if (!session) return <main className="boot"><div className="brand-symbol">T</div><h1>Tong 管理控制台</h1><Notice kind="error">{error}</Notice>{error ? <button onClick={() => void check()}>重新连接</button> : <p>正在检查管理会话…</p>}</main>;
  if (!session.authenticated) return <Login onLogin={login} error={error} initialized={session.initialized} />;
  return <Workspace username={session.username ?? '管理员'} onLogout={() => { setCsrf(); setSession({ authenticated: false }); }} />;
}
function Login({ onLogin, error, initialized }: { onLogin: (data: { csrf: string; username: string }) => void; error: string; initialized?: boolean }) {
  const [username, setUsername] = useState(''); const [password, setPassword] = useState(''); const op = useOperation();
  return <main className="login-layout"><section className="login-intro"><div className="brand"><span className="brand-symbol">T</span><span>Tong<span className="brand-suffix"> / 控制台</span></span></div><div><div className="signal-art" aria-hidden="true"><span /><span /><span /><Radio size={64} /></div><h1>连接，在这里<br />一目了然。</h1><p>管理 QQ 账号，验证协议调用，<br />在同一工作台追踪每一次消息。</p></div><small>Tong Bot · 独立协议管理</small></section><section className="login-form"><div className="login-card"><ShieldCheck size={30} className="accent" /><h2>登录管理控制台</h2><p>使用服务启动时配置的管理员账号。</p><Notice kind="warning">{initialized === false && '管理员尚未初始化，请先完成服务端管理账号配置。'}</Notice><Notice kind="error">{op.error || error}</Notice><form onSubmit={e => { e.preventDefault(); void op.run(async () => { const data = await api.login(username, password); setPassword(''); onLogin(data); }); }}><Field label="管理员账号"><input autoFocus required autoComplete="username" maxLength={64} value={username} onChange={e => setUsername(e.target.value)} /></Field><Field label="密码"><input required type="password" autoComplete="current-password" maxLength={256} value={password} onChange={e => setPassword(e.target.value)} /></Field><button className="primary full-width" disabled={op.busy || initialized === false}>{op.busy ? '正在登录…' : '登录'}</button></form><div className="login-theme"><ThemeSelect /></div></div></section></main>;
}
function Workspace({ username, onLogout }: { username: string; onLogout: () => void }) {
  const [page, setPage] = useState<Page>(route); const [menu, setMenu] = useState(false); const [logout, setLogout] = useState(false);
  const [instances, setInstances] = useState<InstanceStatus[]>([]); const [nodes, setNodes] = useState<NodeStatus[]>([]); const [error, setError] = useState(''); const [nodeError, setNodeError] = useState(''); const [loading, setLoading] = useState(true); const [sign, setSign] = useState<SignStatus | null>(null); const [signError, setSignError] = useState('');
  const live = useLive(); const refreshing = useRef(false); const mounted = useRef(true); const op = useOperation();
  const refresh = useCallback(async () => {
    if (refreshing.current) return;
    refreshing.current = true;
    const [accounts, nodeList, signResult] = await Promise.allSettled([api.instances(), api.nodes(), api.signStatus()]);
    if (mounted.current) {
      if (accounts.status === 'fulfilled') { setInstances(accounts.value); setError(''); } else setError(errorText(accounts.reason));
      if (nodeList.status === 'fulfilled') { setNodes(nodeList.value); setNodeError(''); } else setNodeError(errorText(nodeList.reason));
      if (signResult.status === 'fulfilled') { setSign(signResult.value); setSignError(''); } else setSignError(errorText(signResult.reason));
      setLoading(false);
    }
    refreshing.current = false;
  }, []);
  useEffect(() => {
    mounted.current = true; void refresh();
    const timer = setInterval(() => { if (document.visibilityState === 'visible') void refresh(); }, 5000);
    const visible = () => { if (document.visibilityState === 'visible') void refresh(); };
    document.addEventListener('visibilitychange', visible);
    return () => { mounted.current = false; clearInterval(timer); document.removeEventListener('visibilitychange', visible); };
  }, [refresh]);
  useEffect(() => { const changed = () => { setPage(route()); setMenu(false); }; window.addEventListener('hashchange', changed); return () => window.removeEventListener('hashchange', changed); }, []);
  useEffect(() => { document.title = `${nav.find(n => n.id === page)?.title} · Tong`; }, [page]);
  function navigation() { return <nav aria-label="管理功能">{nav.map(n => <a key={n.id} href={`#${n.id}`} aria-current={page === n.id ? 'page' : undefined} onClick={() => { setPage(n.id); setMenu(false); }}><n.icon size={20} /><span>{n.title}</span>{n.id === 'accounts' && <span className="nav-count">{instances.length}</span>}</a>)}</nav>; }
  const enriched = instances.map(instance => {
    const status = instanceOneBotStatus(instance.id, nodes);
    return { ...instance, signConfigured: sign?.configured, oneBotAvailable: status.available, oneBotState: status.state };
  });
  return <div className="app-shell"><a className="skip-link" href="#page-title" onClick={e => { e.preventDefault(); document.getElementById('page-title')?.focus(); }}>跳转到主要内容</a><aside className="sidebar"><a className="brand" href="#accounts"><span className="brand-symbol">T</span><span>Tong<span className="brand-suffix"> Bot</span></span></a><p className="sidebar-caption">管理控制台</p>{navigation()}<div className="sidebar-bottom"><div className="sidebar-health"><span className={`status-dot ${live.status === 'live' ? 'good' : ''}`} />{live.status === 'live' ? '事件流已连接' : '事件流连接中'}</div><ThemeSelect /><div className="admin-user"><span className="admin-avatar">{username.slice(0, 1).toUpperCase()}</span><span>{username}<small>管理员</small></span><button className="icon-button" aria-label="退出管理登录" onClick={() => setLogout(true)}><LogOut size={18} /></button></div></div></aside><div className="workspace"><header className="topbar"><button className="icon-button mobile-menu" aria-label="打开导航菜单" onClick={() => setMenu(true)}><Menu size={22} /></button><span>Tong / {nav.find(n => n.id === page)?.title}</span><span className="topbar-right"><ShieldCheck size={16} />管理会话已验证</span></header><main className="main-content"><Notice kind="error">{error && <>{error} <button className="small" onClick={() => void refresh()}>重试</button></>}</Notice>
    {page === 'accounts' && <Accounts instances={enriched} nodes={nodes} loading={loading} refresh={refresh} />}
    {page === 'debug' && <Debug instances={enriched} live={live} />}
    {page === 'logs' && <Logs instances={instances} live={live} />}
    {page === 'nodes' && <Connections nodes={nodes} instances={enriched} nodeError={nodeError} onChanged={() => void refresh()}><SignHealth status={sign} error={signError} /><AccountAuth instances={enriched} nodes={nodes} /></Connections>}
  </main><footer className="workspace-footer"><span>Tong Bot</span><span>实时数据 · 本机服务</span></footer></div>
    {menu && <Modal title="导航" onClose={() => setMenu(false)}><div className="mobile-nav">{navigation()}<ThemeSelect /><button onClick={() => { setMenu(false); setLogout(true); }}>退出管理登录</button></div></Modal>}
    {logout && <Modal title="退出管理登录" onClose={() => setLogout(false)}><p>退出此浏览器的管理会话。QQ 实例继续运行。</p><Notice kind="error">{op.error}</Notice><div className="form-actions"><button autoFocus onClick={() => setLogout(false)}>取消</button><button className="primary" disabled={op.busy} onClick={() => void op.run(async () => { await api.logout(); onLogout(); })}>{op.busy ? '正在退出…' : '退出登录'}</button></div></Modal>}
  </div>;
}
function AccountAuth({ instances, nodes }: { instances: InstanceStatus[]; nodes: NodeStatus[] }) {
  return <><h2 className="section-title">账号认证上下文</h2><div className="node-grid">{instances.map(i => <article className="panel" key={i.id}><div className="panel-title"><h3>{i.displayName}</h3><Badge tone={i.signHealthy ? 'good' : 'warn'}>{signMissing(i, nodes) ? '配置缺失' : i.signHealthy ? '健康' : '未就绪'}</Badge></div><p className="muted">{i.tokenReady ? '认证上下文已就绪' : '认证上下文未就绪'} · {i.profile}</p>{i.error && <p className="inline-error">{statusError(i.error)}</p>}</article>)}</div></>;
}

export function SignHealth({ status, error }: { status: SignStatus | null; error: string }) {
  return <section className="panel sign-health"><div className="panel-title"><h2>签名服务健康</h2><Badge tone={!status ? 'neutral' : status.healthy ? 'good' : 'warn'}>{!status ? '未报告' : !status.configured ? '配置缺失' : status.healthy ? '服务健康' : '服务异常'}</Badge></div><Notice kind="error">{error || (status?.error ? statusError(status.error) : null)}</Notice>{status && <><p className="muted">服务环境：{status.hostOs || '未知'} / {status.hostArch || '未知'}</p><div className="profile-health">{status.profiles.map(profile => <div key={profile.profile}><code>{profile.profile}</code><Badge tone={profile.available ? 'good' : 'warn'}>{profile.available ? '可用' : '不可用'}</Badge><span className="muted">{profile.transport}</span></div>)}</div></>}<p className="footnote">这是服务独立健康状态，服务端缓存 10 秒。账号是否完成认证请查看下方认证上下文。</p></section>;
}
