import { useEffect, useRef, useState } from 'react';
import { Check, KeyRound, Music, Network, Radio, RefreshCw, Save, Settings2 } from 'lucide-react';
import { MusicSettingsPanel } from './MusicSettings';
import { DefaultNodesPanel } from './DefaultNodes';
import { api, errorText, type SignInput, type SignQuotaResult, type SignSettings } from './api';
import { PasswordField, SignFields, normalizeSignUrl, passwordError } from './FormFields';
import { quotaText, savedQuotaText, useSignQuota, type QuotaResource } from './signQuota';
import { ThemeToggle } from './tong/components/theme-toggle';
import { useTheme } from './appearance';
import { useLayout } from './tong/contexts/NavigationContext';
import { Notice, useOperation } from './ui';
import { Button } from './tong/components/ui/button';
import { useResource } from './workspaceData';

export function SignForm({ value, onSaved, quota }: { value: SignSettings; onSaved: (next: SignSettings) => void; quota?: QuotaResource }) {
  const [url, setUrl] = useState(value.url); const [token, setToken] = useState('');
  const [feedback, setFeedback] = useState(''); const [tested, setTested] = useState<SignQuotaResult | null>(null);
  const local = useSignQuota();
  const saved = quota ?? local;
  const { load } = saved;
  useEffect(() => { if (value.configured) load(); }, [value.configured, load]);
  const edited = token !== '' || normalizeSignUrl(url) !== normalizeSignUrl(value.url);
  const summary = edited
    ? (tested ? quotaText(tested) : '测试连接后可查看新配置的额度')
    : value.configured ? savedQuotaText(saved) : '尚未配置签名服务';
  const [testing, setTesting] = useState(false); const [testError, setTestError] = useState(''); const op = useOperation();
  const form = useRef<HTMLFormElement>(null); const controller = useRef<AbortController | null>(null);
  const cancel = () => { controller.current?.abort(); controller.current = null; setTesting(false); };
  useEffect(() => () => controller.current?.abort(), []);
  const changed = () => { cancel(); setFeedback(''); setTested(null); setTestError(''); op.setError(''); };
  const payload = (): SignInput => ({ url: url.trim(), token: token || undefined, revision: value.revision });
  async function test() {
    if (controller.current || !form.current?.reportValidity()) return;
    const request = new AbortController(); controller.current = request;
    setTesting(true); setTested(null); setFeedback(''); setTestError(''); op.setError('');
    try {
      const { quota, quotaError } = await api.testSignSettings(payload(), request.signal);
      if (controller.current !== request) return;
      const result = { quota, quotaError };
      setTested(result);
      if (!edited) saved.applyTest(result);
      setFeedback('连接测试通过，当前签名服务可用。');
    } catch (cause) { if (controller.current === request && !request.signal.aborted) setTestError(errorText(cause)); }
    finally { if (controller.current === request) { controller.current = null; setTesting(false); } }
  }
  return <form method="post" action="/admin/api/settings/sign" ref={form} aria-label="签名服务配置" aria-busy={op.busy} onSubmit={e => { e.preventDefault(); cancel(); void op.run(async () => {
    setFeedback(''); setTestError(''); setTested(null);
    const next = await api.saveSignSettings(payload());
    setUrl(next.url); setToken(''); setFeedback('签名配置已保存并应用，重启后会自动恢复。');
    onSaved(next); load(true);
  }); }}><fieldset className="form-fields" disabled={op.busy}><legend className="sr-only">签名服务配置</legend>
    <SignFields url={url} token={token} hasToken={value.hasToken} savedUrl={value.url} onUrl={next => { changed(); setUrl(next); }} onToken={next => { changed(); setToken(next); }} />
    <Notice kind="error">{op.error || testError}</Notice><Notice kind="success">{feedback}</Notice>
    <div className="notice sign-quota">
      <span role="status" aria-atomic="true">{summary}</span>
      {!edited && value.configured && <Button variant="ghost" size="sm" type="button" disabled={testing || saved.loading} onClick={() => load(true)}><RefreshCw size={14} />刷新额度</Button>}
    </div>
    {testing && <p role="status">正在测试连接，最多等待 10 秒…</p>}
    <div className="form-actions">{testing ? <Button variant="outline" type="button" onClick={() => { cancel(); setFeedback('已取消连接测试。'); }}>取消测试</Button> : <Button variant="outline" type="button" disabled={op.busy} onClick={() => void test()}>{tested ? <Check size={16} /> : <Radio size={16} />}测试连接</Button>}
    <Button type="submit" disabled={op.busy}><Save size={16} />{op.busy ? '正在保存…' : '保存签名配置'}</Button></div>
  </fieldset></form>;
}
export function Settings({ username, onPasswordChanged, onSignSaved, quota }: { username: string; onPasswordChanged: () => void; onSignSaved: () => void; quota?: QuotaResource }) {
  const { appearance, setAppearance } = useTheme(); const layout = useLayout();
  const [reset, setReset] = useState(0);
  const resource = useResource(api.signSettings, true, 0); const reload = useOperation(); const [editing, setEditing] = useState<SignSettings | null>(null); const [tab, setTab] = useState(() => new URLSearchParams(location.hash.split('?')[1] ?? '').get('tab') === 'defaults' ? 'defaults' : 'sign');
  useEffect(() => { if (resource.data && !editing) setEditing(resource.data); }, [resource.data, editing]);
  return <><div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>系统设置</h1><p>签名服务、默认节点、音乐卡片、管理账号与界面外观</p></div></div>
    <div className="settings-layout"><nav aria-label="设置分类" className="settings-nav">{[{ id: 'sign', title: '签名服务', icon: Radio }, { id: 'defaults', title: '默认节点', icon: Network }, { id: 'music', title: '音乐卡片', icon: Music }, { id: 'security', title: '账号安全', icon: KeyRound }, { id: 'appearance', title: '界面外观', icon: Settings2 }].map(item => <button key={item.id} aria-current={tab === item.id ? 'page' : undefined} onClick={() => setTab(item.id)}><item.icon size={18} />{item.title}</button>)}</nav>
    <section className="panel settings-panel">
    {tab === 'defaults' && <DefaultNodesPanel />}
    {tab === 'music' && <MusicSettingsPanel />}
    {tab === 'sign' && <>
      <div className="panel-title"><h2>签名服务</h2><Button variant="ghost" size="sm" disabled={resource.loading || reload.busy} onClick={() => void reload.run(async () => {
        const next = await api.signSettings(); resource.replace(() => next); setEditing(next); setReset(value => value + 1);
        if (next.configured) quota?.load(true);
      })}><RefreshCw size={14} />{resource.loading || reload.busy ? '正在读取…' : '重新读取'}</Button></div>
      <p className="form-description">保存后立即应用。更换服务前请先停止运行中的账号。</p>
      <Notice kind="error">{reload.error || resource.error}</Notice>
      {!editing && <p role="status">{resource.loading ? '正在读取签名配置…' : '配置暂不可用，请重新读取。'}</p>}
      {editing && <SignForm key={reset} value={editing} quota={quota} onSaved={next => { resource.replace(() => next); setEditing(next); onSignSaved(); }} />}
    </>}
    {tab === 'security' && <><h2>管理员账号</h2><p className="form-description">当前账号：{username}。修改密码后，所有浏览器需要重新登录。</p><PasswordSettings onChanged={onPasswordChanged} /></>}
    {tab === 'appearance' && <><h2>界面外观</h2><p className="form-description">使用 Tong 的浅紫主题，主题和导航偏好保存在当前浏览器。</p><div className="tong-appearance-options"><ThemeToggle /><label className="check"><input type="checkbox" checked={appearance.sidebarPinned} onChange={event => setAppearance({ sidebarPinned: event.target.checked })} />钉住侧栏展开</label><div className="form-actions"><Button variant="outline" onClick={() => layout.setEditing(true)}>编辑导航</Button><Button variant="ghost" onClick={layout.reset}>恢复默认导航</Button></div></div><div className="settings-about"><h3>关于界面</h3><p>Tong.Bot 使用来自 SnowLuma 的主题与基础控件，业务页面连接 Tong.Bot 管理 API。</p><a href="/admin/licenses/SnowLuma-LICENSE.txt" target="_blank" rel="noreferrer">查看 SnowLuma 原始许可</a></div></>}
    </section></div></>;
}
function PasswordSettings({ onChanged }: { onChanged: () => void }) {
  const [current, setCurrent] = useState(''); const [next, setNext] = useState(''); const op = useOperation();
  return <form method="post" onSubmit={e => { e.preventDefault(); void op.run(async () => { await api.changePassword(current, next); setCurrent(''); setNext(''); onChanged(); }); }}>
    <PasswordField name="current-password" label="当前密码" required autoComplete="current-password" maxLength={256} value={current} onChange={e => setCurrent(e.target.value)} />
    <PasswordField name="new-password" label="新密码" required autoComplete="new-password" validate={passwordError} maxLength={256} hint="至少 12 个字符，最多 256 字节" value={next} onChange={e => setNext(e.target.value)} />
    <Notice kind="error">{op.error}</Notice><Button type="submit" disabled={op.busy}>{op.busy ? '正在保存…' : '修改密码并重新登录'}</Button>
  </form>;
}
