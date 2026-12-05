import { useEffect, useRef, useState, type ReactNode } from 'react';
import { ArrowRight, KeyRound, ShieldCheck, Sparkles } from 'lucide-react';
import { api, ApiError, setCsrf, type AuthSession } from './api';
import { Field, Notice, useOperation } from './ui';
import { ThemeToggle } from './tong/components/theme-toggle';
import { Button } from './tong/components/ui/button';
import { Input } from './tong/components/ui/input';
import { Card, CardContent } from './tong/components/ui/card';
import { PasswordField, SignFields, passwordError } from './FormFields';

export function AuthFrame({ children, setup = false }: { children: ReactNode; setup?: boolean }) {
  return <main className="auth-screen">
    <div className="auth-decoration" aria-hidden="true" />
    <header className="auth-header"><a className="auth-brand" href="/admin/"><span className="brand-symbol">T</span><span>Tong.Bot<small>OneBot v11 控制台</small></span></a><ThemeToggle /></header>
    <div className={`auth-content${setup ? ' setup-content' : ''}`}><div className="auth-heading"><span className="auth-emblem"><Sparkles size={27} /></span><h1>{setup ? '欢迎使用 Tong.Bot' : '欢迎回来'}</h1><p>{setup ? '一次完成设置，开始管理你的 QQ 账号。' : '登录控制台，查看账号与服务状态。'}</p></div>
    <Card className="auth-card"><CardContent className="auth-card-content">{children}</CardContent></Card>
    <p className="auth-footer">Tong.Bot <span>界面组件源自 SnowLuma</span></p></div>
  </main>;
}
export function Login({ onLogin, error, initialized }: { onLogin: (data: AuthSession) => void; error: string; initialized?: boolean }) {
  const [creating, setCreating] = useState(initialized === false);
  const [username, setUsername] = useState(''); const [password, setPassword] = useState('');
  const [url, setUrl] = useState(''); const [token, setToken] = useState(''); const [skip, setSkip] = useState(false);
  const [created, setCreated] = useState<AuthSession | null>(null); const [stage, setStage] = useState('');
  const uncertain = useRef(false); const op = useOperation(); const title = useRef<HTMLHeadingElement>(null); const errorSummary = useRef<HTMLDivElement>(null);
  useEffect(() => { title.current?.focus(); }, [creating]);
  useEffect(() => { if (op.error) errorSummary.current?.focus(); }, [op.error]);
  useEffect(() => { if (initialized !== false) { setCreated(null); setCreating(false); } }, [initialized]);
  async function recover() {
    const session = await api.session();
    uncertain.current = false;
    if (session.authenticated && session.csrf && session.username) {
      const saved = { csrf: session.csrf, username: session.username };
      setCsrf(saved.csrf); setCreated(saved); setPassword(''); return saved;
    }
    if (session.initialized) { setCreating(false); throw new Error('管理员已创建，请登录后在系统设置中补充签名配置。'); }
    return null;
  }
  async function submit() {
    if (!creating) {
      setStage('正在登录…'); const data = await api.login(username, password); setPassword(''); onLogin(data); return;
    }
    let session = created;
    if (!session && uncertain.current) { setStage('正在确认初始化结果…'); session = await recover(); }
    if (!session) {
      setStage('正在创建管理员…');
      try { session = await api.setup(username, password); }
      catch (cause) {
        if (cause instanceof ApiError && cause.status !== 409 && cause.status < 500) throw cause;
        uncertain.current = true;
        session = await recover();
        if (!session) throw cause;
      }
      setCsrf(session.csrf); setCreated(session); setPassword('');
    }
    if (!skip) {
      setStage('正在保存签名配置…');
      const current = await api.signSettings();
      await api.saveSignSettings({ url: url.trim(), token, revision: current.revision });
    }
    setToken(''); onLogin(session);
  }
  return <AuthFrame setup={creating}><div className="form-title"><KeyRound size={20} /><h2 id="auth-title" ref={title} tabIndex={-1}>{creating ? '初始化控制台' : '登录管理控制台'}</h2></div>
    <p className="form-description">{creating ? '设置管理员账号和签名服务，完成后自动登录。签名也可以稍后配置。' : '输入管理员账号与密码。'}</p>
    <Notice kind="success">{created && '管理员已保存。继续保存签名配置，或选择稍后配置进入面板。'}</Notice>
    <div ref={errorSummary} tabIndex={-1}><Notice kind="error">{op.error || error}</Notice></div>
    <form method="post" action={creating ? '/admin/api/setup' : '/admin/api/auth/login'} aria-labelledby="auth-title" aria-busy={op.busy} onSubmit={e => { e.preventDefault(); void op.run(submit); }}>
      <fieldset className="form-fields" disabled={op.busy || !!created}><legend className="sr-only">管理员账号</legend>
      <Field label="管理员账号" hint={creating ? '1–64 位字母、数字、下划线、点或短横线' : undefined}><Input name="username" required autoComplete="username" autoCorrect="off" autoCapitalize="none" spellCheck={false} maxLength={64} pattern="[a-zA-Z0-9_.\-]+" value={username} onChange={e => setUsername(e.target.value)} /></Field>
      {!created && <PasswordField label="密码" name="password" required autoComplete={creating ? 'new-password' : 'current-password'} validate={value => passwordError(value, creating)} maxLength={256} hint={creating ? '至少 12 个字符，最多 256 字节，可使用密码管理器生成。' : undefined} value={password} onChange={e => setPassword(e.target.value)} />}
      </fieldset>
      {creating && <fieldset className="setup-sign" disabled={op.busy}><legend>签名服务</legend><label className="check"><input type="checkbox" checked={skip} onChange={e => setSkip(e.target.checked)} />稍后配置签名</label>
        {!skip && <SignFields url={url} token={token} onUrl={setUrl} onToken={setToken} />}
        <p className="muted">{skip ? '进入面板后，可在系统设置中配置签名服务。' : '配置会直接保存，服务状态将在面板中检测。'}</p>
      </fieldset>}
      <Button type="submit" className="auth-submit" disabled={op.busy}>{op.busy ? stage : creating ? '完成设置并进入控制台' : '登录'}<ArrowRight size={16} /></Button>
    </form>
    <p className="auth-hint"><ShieldCheck size={14} />管理登录与 QQ 账号登录相互独立</p>
  </AuthFrame>;
}
