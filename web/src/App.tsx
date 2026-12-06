import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import { api, errorText, setCsrf } from './api';
import { Notice } from './ui';
import { AppearanceProvider } from './appearance';
import type { Session } from './types';
const Login = lazy(() => import('./Auth').then(module => ({ default: module.Login })));
const Workspace = lazy(() => import('./Workspace').then(module => ({ default: module.Workspace })));
export { SignHealth } from './Health';

export function App() { return <AppearanceProvider><AuthBoundary /></AppearanceProvider>; }
function AuthBoundary() {
  const [session, setSession] = useState<Session | null>(null); const [error, setError] = useState('');
  const check = useCallback(async () => { try { const result = await api.session(); setCsrf(result.csrf); setSession(result); setError(''); } catch (e) { setError(errorText(e)); } }, []);
  useEffect(() => { void check(); const expired = () => { setCsrf(); setSession({ authenticated: false }); setError('管理会话已结束，请重新登录。'); }; window.addEventListener('tong:unauthorized', expired); return () => window.removeEventListener('tong:unauthorized', expired); }, [check]);
  const login = (data: { csrf: string; username: string }) => { setCsrf(data.csrf); setSession({ ...data, authenticated: true }); setError(''); };
  if (!session) return <main className="boot"><div className="brand-symbol">T</div><h1>Tong 管理控制台</h1><Notice kind="error">{error}</Notice>{error ? <button onClick={() => void check()}>重新连接</button> : <p>正在检查管理会话…</p>}</main>;
  if (!session.authenticated) return <Suspense fallback={<p role="status">正在加载登录页面…</p>}><Login onLogin={login} error={error} initialized={session.initialized} /></Suspense>;
  return <Suspense fallback={<p role="status">正在加载控制台…</p>}><Workspace username={session.username ?? '管理员'} onLogout={() => { setCsrf(); setSession({ authenticated: false }); }} /></Suspense>;
}
