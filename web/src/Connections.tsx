import { useEffect, useId, useRef, useState } from 'react';
import { Eye, EyeOff, Pencil, Plus, RefreshCw, RotateCw, Trash2, Users } from 'lucide-react';
import { api, ApiError, statusError } from './api';
import { stateName } from './Accounts';
import { nodeAvailable } from './nodeStatus';
import { Badge, CopyButton, Empty, Field, Modal, Notice, useOperation } from './ui';
import { useResource, type Resource } from './workspaceData';
import { CONNECTION_KINDS, connectionAddress, connectionDefaults, connectionFields, createConnectionInput, isListener, newSecret, validateConnection, type SecretEdit } from './connectionModel';
import type { ConnectionFields, ConnectionKind, ConnectionView, InstanceStatus } from './types';

const conflictText = '配置已被其他操作更新（409）。当前编辑已保留，请读取最新配置后核对再保存。';
const isConflict = (error: unknown) => error instanceof ApiError && error.status === 409 && (error.code ?? error.message).toUpperCase() === 'ONEBOT_REVISION_CONFLICT';
function savedMessage(connection: ConnectionView) {
  return connection.status?.state === 'error' || connection.status?.error ? `“${connection.name}”配置已保存，但连接运行异常，请查看列表中的错误信息。` :
    `“${connection.name}”配置已保存${connection.enabled ? '并立即应用' : '，当前未启用'}。`;
}
const filters = [{ kind: 'all', title: '全部类型' }, ...CONNECTION_KINDS] as const;
export function Connections({ instances, resource, initialAccount = '' }: { instances: InstanceStatus[]; resource?: Resource<ConnectionView[]>; initialAccount?: string }) {
  const own = useResource(api.connections, !resource);
  const source = resource ?? own;
  const items = source.data ?? [];
  const count = (value: number) => source.data === null ? '—' : value;
  const [kind, setKind] = useState<ConnectionKind | 'all'>('all');
  const [account, setAccount] = useState(initialAccount);
  const [query, setQuery] = useState(''); const [state, setState] = useState('all');
  const [editor, setEditor] = useState<{ kind: ConnectionKind; original?: ConnectionView } | null>(null);
  const [deleting, setDeleting] = useState<ConnectionView | null>(null);
  const [message, setMessage] = useState(''); const op = useOperation();
  const suspend = source.suspend;
  useEffect(() => { if (editor || deleting) return suspend(); }, [editor, deleting, suspend]);
  function updateSaved(saved: ConnectionView) {
    source.replace(current => (current ?? []).some(c => c.id === saved.id) ? current!.map(c => c.id === saved.id ? saved : c) : [...(current ?? []), saved]);
    setMessage(savedMessage(saved));
  }
  async function toggle(item: ConnectionView) {
    await op.run(async () => {
      const resume = source.suspend(); setMessage('');
      try { updateSaved(await api.updateConnection(item.id, { ...connectionFields(item), enabled: !item.enabled, revision: item.revision })); }
      catch (error) { if (isConflict(error)) throw new Error('连接配置已变更（409），请刷新列表后重新操作。未自动重试启停。'); throw error; }
      finally { resume(); }
    });
  }
  const scoped = items.filter(c => !account || c.instanceId === account);
  const shown = scoped.filter(c => (kind === 'all' || c.kind === kind) && `${c.name} ${connectionAddress(c)}`.toLowerCase().includes(query.toLowerCase()) && (state === 'all' || (state === 'error' ? !!c.status?.error || c.status?.state === 'error' : state === 'enabled' ? c.enabled : !c.enabled)));
  return <>
    <div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>OneBot 连接</h1><p>{count(items.length)} 个连接 · {count(items.filter(c => c.enabled).length)} 个已启用</p></div><button className="primary" disabled={items.length >= 32 || !instances.length} onClick={() => setEditor({ kind: kind === 'all' ? 'http_api' : kind })}><Plus size={16} />新增连接</button></div>
    {items.length >= 32 && <Notice kind="warning">已达到 32 个连接上限，请删除不需要的连接后再新增。</Notice>}
    <div className="connections-layout"><aside className="account-picker"><h2><Users size={16} />账号</h2><div className="account-picker-list"><button className={!account ? 'selected' : ''} aria-pressed={!account} onClick={() => setAccount('')}>全部账号<span>{count(items.length)}</span></button>{instances.map(i => <button key={i.id} className={account === i.id ? 'selected' : ''} aria-pressed={account === i.id} onClick={() => setAccount(i.id)}><span><strong>{i.displayName}</strong><small>{i.uin || '尚未登录'}</small></span><span>{count(items.filter(c => c.instanceId === i.id).length)}</span></button>)}</div><div className="mobile-account-filter"><Field label="所属账号"><select value={account} onChange={e => setAccount(e.target.value)}><option value="">全部账号</option>{instances.map(i => <option key={i.id} value={i.id}>{i.displayName}</option>)}</select></Field></div></aside>
    <section className="connections-content">
      <div className="tabs connection-tabs" role="tablist" aria-label="连接类型">{filters.map((item, index) => <button key={item.kind} id={`connection-tab-${item.kind}`} role="tab" aria-selected={kind === item.kind} aria-controls="connection-panel" tabIndex={kind === item.kind ? 0 : -1} onClick={() => setKind(item.kind)} onKeyDown={e => {
        const next = e.key === 'ArrowRight' ? (index + 1) % filters.length : e.key === 'ArrowLeft' ? (index + filters.length - 1) % filters.length : e.key === 'Home' ? 0 : e.key === 'End' ? filters.length - 1 : -1;
        if (next >= 0) { e.preventDefault(); setKind(filters[next].kind); document.getElementById(`connection-tab-${filters[next].kind}`)?.focus(); }
      }}>{item.title}<span className="tab-count">{count(item.kind === 'all' ? scoped.length : scoped.filter(c => c.kind === item.kind).length)}</span></button>)}</div>
      <search className="toolbar connections-toolbar" aria-label="筛选连接"><Field label="搜索连接"><input type="search" placeholder="名称或地址" value={query} onChange={e => setQuery(e.target.value)} /></Field><Field label="连接状态"><select value={state} onChange={e => setState(e.target.value)}><option value="all">全部状态</option><option value="enabled">已启用</option><option value="disabled">已停用</option><option value="error">运行异常</option></select></Field><button disabled={op.busy} onClick={() => void source.refresh()}><RefreshCw size={15} />刷新连接</button><span className="count">{count(shown.length)} 个连接</span></search>
      <Notice kind="error">{source.error && <>{source.error} {source.data !== null && '正在显示上次数据。'}</>}</Notice><Notice kind="error">{op.error}</Notice><Notice>{message}</Notice>
      <div id="connection-panel" role="tabpanel" aria-labelledby={`connection-tab-${kind}`}>
        {source.loading && source.data === null ? <div className="loading">正在读取连接配置…</div> : source.error && source.data === null ? <Empty title="连接配置读取失败">请点击“刷新连接”重试。</Empty> : !shown.length ? <Empty title={items.length ? '没有符合条件的连接' : '尚未配置 OneBot 连接'}>{instances.length ? '选择连接类型并新增连接，或调整筛选条件。' : <a href="#accounts">先创建账号实例，再添加连接。</a>}</Empty> : <div className="connection-list">{shown.map(item => <ConnectionRow key={item.id} item={item} account={instances.find(i => i.id === item.instanceId)} busy={op.busy} onToggle={() => void toggle(item)} onEdit={() => setEditor({ kind: item.kind, original: item })} onDelete={() => setDeleting(item)} />)}</div>}
      </div>
      <details className="connection-help"><summary>连接类型与接入说明</summary><dl>{CONNECTION_KINDS.map(k => <div key={k.kind}><dt>{k.title}</dt><dd>{k.description}</dd></div>)}</dl><p>保存立即生效，消息格式为数组。监听状态仅表示端口可用，不代表已有客户端连接。</p><p>监听 0.0.0.0 或 :: 时，客户端请使用服务器实际 IP 地址。Docker 部署需映射对应端口。</p></details>
    </section></div>
    {editor && <ConnectionEditor key={editor.original?.id ?? `new-${editor.kind}`} kind={editor.kind} original={editor.original} instances={instances} initialInstanceId={account || instances[0]?.id || ''} onClose={() => setEditor(null)} onSaved={saved => { updateSaved(saved); setEditor(null); }} />}
    {deleting && <DeleteConnection original={deleting} onClose={() => setDeleting(null)} onDeleted={() => { source.replace(current => (current ?? []).filter(c => c.id !== deleting.id)); setMessage(`“${deleting.name}”已删除。`); setDeleting(null); }} />}
  </>;
}
function ConnectionRow({ item, account, busy, onToggle, onEdit, onDelete }: { item: ConnectionView; account?: InstanceStatus; busy: boolean; onToggle: () => void; onEdit: () => void; onDelete: () => void }) {
  const switchId = useId(); const address = connectionAddress(item);
  return <article className="connection-row"><div className="connection-row-main"><div className="connection-identity"><div className="connection-name"><h2>{item.name}</h2><span className="kind-label">{CONNECTION_KINDS.find(k => k.kind === item.kind)?.title}</span></div><span className="muted">{account?.displayName ?? item.instanceId}</span></div><div className="connection-endpoint"><code>{address}</code><CopyButton text={address} label="复制地址" /></div><div className="connection-runtime"><Badge tone={item.status?.state === 'error' ? 'bad' : item.enabled && item.status && nodeAvailable(item.status) ? 'good' : 'neutral'}>{stateName(item.status?.state ?? '未报告')}</Badge><small>{item.enabled ? '已启用' : '已停用'} · {item.hasAccessToken ? '已设令牌' : '无令牌'}</small></div><div className="connection-row-actions"><label className="switch" htmlFor={switchId}><input id={switchId} type="checkbox" checked={item.enabled} disabled={busy} onChange={onToggle} aria-label={`启用 ${item.name}`} /><span aria-hidden="true" /></label><button className="icon-button" aria-label={`编辑 ${item.name}`} disabled={busy} onClick={onEdit}><Pencil size={16} /></button><button className="icon-button danger-text" aria-label={`删除 ${item.name}`} disabled={busy} onClick={onDelete}><Trash2 size={16} /></button></div></div>
    {item.status?.error && <p className="row-error" role="alert">{statusError(item.status.error)}</p>}
    <details className="connection-details"><summary>参数与投递统计</summary><dl className="connection-facts"><div><dt>心跳 / 重连 / 超时</dt><dd>{item.heartbeatSeconds}s / {item.reconnectSeconds}s / {item.requestTimeoutSeconds}s</dd></div><div><dt>上报自身消息</dt><dd>{item.reportSelfMessage ? '开启' : '关闭'}</dd></div><div><dt>已发送 / 失败 / 丢失</dt><dd>{String(item.status?.sent ?? 0)} / {String(item.status?.failures ?? 0)} / {String(item.status?.lost ?? 0)}</dd></div>{item.kind === 'http_post' && <div><dt>HTTP 签名密钥</dt><dd>{item.hasHttpSecret ? '已设置' : '未设置'}</dd></div>}</dl></details>
  </article>;
}

export function ConnectionEditor({ kind: initialKind, original, instances, initialInstanceId, onClose, onSaved }: {
  kind: ConnectionKind; original?: ConnectionView; instances: InstanceStatus[]; initialInstanceId: string;
  onClose: () => void; onSaved: (saved: ConnectionView) => void;
}) {
  const [kind, setKind] = useState(initialKind);
  const [base, setBase] = useState(original); const [fields, setFields] = useState<ConnectionFields>(() => original ? connectionFields(original) : connectionDefaults(kind, initialInstanceId));
  const [token, setToken] = useState<SecretEdit>({ mode: 'keep', value: '' }); const [secret, setSecret] = useState<SecretEdit>({ mode: 'keep', value: '' });
  const [conflict, setConflict] = useState(false); const [message, setMessage] = useState(''); const op = useOperation(); const errorSummary = useRef<HTMLDivElement>(null);
  const enabledId = useId(); const selfId = useId(); const formTitle = useId();
  const title = CONNECTION_KINDS.find(item => item.kind === kind)!.title;
  const set = <K extends keyof ConnectionFields>(key: K, value: ConnectionFields[K]) => { setFields(current => ({ ...current, [key]: value })); op.setError(''); };
  useEffect(() => { if (op.error) errorSummary.current?.focus(); }, [op.error]);
  async function submit() {
    await op.run(async () => {
      const input = createConnectionInput(fields, token, secret, base); const validation = validateConnection(input, base);
      if (validation) throw new Error(validation);
      try {
        const saved = base ? await api.updateConnection(base.id, { ...input, revision: base.revision }) : await api.createConnection(input);
        setToken({ mode: 'keep', value: '' }); setSecret({ mode: 'keep', value: '' }); onSaved(saved);
      } catch (error) { if (isConflict(error)) { setConflict(true); throw new Error(conflictText); } throw error; }
    });
  }
  async function loadLatest() {
    await op.run(async () => {
      const latest = (await api.connections()).find(item => item.id === base?.id);
      if (!latest) throw new Error('此连接已被删除。请取消编辑并刷新列表。');
      setBase(latest); setFields(connectionFields(latest)); setToken({ mode: 'keep', value: '' }); setSecret({ mode: 'keep', value: '' }); setConflict(false); setMessage('已加载最新配置，请核对后保存。');
    });
  }
  return <Modal title={base ? `编辑${title}连接` : `新增${title}连接`} onClose={onClose} wide>
    <form className="connection-form" aria-labelledby={formTitle} method="post" action="/admin/api/onebot/connections" onSubmit={e => { e.preventDefault(); void submit(); }}>
      <p id={formTitle} className="muted">{base ? '保存后立即应用修改。连接类型创建后不可更改。' : '新连接默认停用。填写配置后，可勾选启用或稍后从列表开启。'}</p>
      <fieldset disabled={op.busy}><legend>基本配置</legend>
        {!base && <Field label="连接类型"><select value={kind} onChange={e => { const next = e.target.value as ConnectionKind; setKind(next); setFields(current => ({ ...connectionDefaults(next, current.instanceId), name: current.name, enabled: current.enabled })); setSecret({ mode: 'keep', value: '' }); }}>{CONNECTION_KINDS.map(k => <option key={k.kind} value={k.kind}>{k.title}</option>)}</select></Field>}
        <Field label="连接名称（必填）" hint="最多 64 个字符，同一账号内名称不可重复。"><input autoFocus name="name" required maxLength={64} value={fields.name} onChange={e => set('name', e.target.value)} placeholder="例如：生产机器人" /></Field>
        <Field label="所属账号（必填）"><select name="instanceId" required value={fields.instanceId} onChange={e => set('instanceId', e.target.value)}><option value="">请选择账号</option>{instances.map(instance => <option key={instance.id} value={instance.id}>{instance.displayName} {instance.uin || ''}</option>)}{fields.instanceId && !instances.some(i => i.id === fields.instanceId) && <option value={fields.instanceId}>{fields.instanceId}（账号不可用）</option>}</select></Field>
        <div className="connection-check"><input id={enabledId} name="enabled" type="checkbox" checked={fields.enabled} onChange={e => set('enabled', e.target.checked)} /><label htmlFor={enabledId}>保存后启用连接</label></div>
      </fieldset>
      <fieldset disabled={op.busy}><legend>{isListener(kind) ? '监听配置' : '目标配置'}</legend>
        {isListener(kind) ? <><Field label="监听 IP（必填）" hint="IPv4 或 IPv6，例如 127.0.0.1、0.0.0.0、::1。"><input name="host" required maxLength={64} autoCorrect="off" autoCapitalize="none" spellCheck={false} value={fields.host} onChange={e => set('host', e.target.value)} /></Field><Field label="监听端口（必填）"><input name="port" type="number" required min={1024} max={65535} step={1} inputMode="numeric" value={fields.port || ''} onChange={e => set('port', Number(e.target.value))} /></Field></> : <Field label="目标 URL（必填）" hint="不能包含用户名、密码、查询参数或片段；认证请使用下方令牌与签名密钥。"><input name="url" type="url" required maxLength={2048} autoCorrect="off" autoCapitalize="none" spellCheck={false} placeholder={kind === 'reverse_ws' ? 'wss://example.com/onebot' : 'https://example.com/events'} value={fields.url} onChange={e => set('url', e.target.value)} /></Field>}
      </fieldset>
      <fieldset disabled={op.busy}><legend>认证</legend>
        <SecretField name="accessToken" label="访问令牌" hasValue={base?.hasAccessToken ?? false} editing={!!base} required={!base?.hasAccessToken && kind !== 'http_post'} allowClear={kind === 'http_post'} value={token} onChange={value => { setToken(value); op.setError(''); }} />
        {kind === 'http_post' && <SecretField name="httpSecret" label="HTTP 签名密钥" hasValue={base?.hasHttpSecret ?? false} editing={!!base} allowClear value={secret} onChange={value => { setSecret(value); op.setError(''); }} />}
      </fieldset>
      <details className="advanced-settings"><summary>高级设置</summary><fieldset disabled={op.busy}><legend className="sr-only">连接行为</legend>
        <Field label="心跳间隔（秒）"><input name="heartbeatSeconds" type="number" min={5} max={3600} step={1} required value={fields.heartbeatSeconds || ''} onChange={e => set('heartbeatSeconds', Number(e.target.value))} /></Field>
        <Field label="重连间隔（秒）"><input name="reconnectSeconds" type="number" min={1} max={300} step={1} required value={fields.reconnectSeconds || ''} onChange={e => set('reconnectSeconds', Number(e.target.value))} /></Field>
        <Field label="请求超时（秒）"><input name="requestTimeoutSeconds" type="number" min={1} max={120} step={1} required value={fields.requestTimeoutSeconds || ''} onChange={e => set('requestTimeoutSeconds', Number(e.target.value))} /></Field>
        <div className="connection-check"><input id={selfId} name="reportSelfMessage" type="checkbox" checked={fields.reportSelfMessage} onChange={e => set('reportSelfMessage', e.target.checked)} /><label htmlFor={selfId}>上报自身消息</label></div><p className="footnote">消息格式：OneBot 消息段数组。</p>
      </fieldset></details>
      <Notice>{message}</Notice><div ref={errorSummary} tabIndex={-1}><Notice kind="error">{op.error}</Notice></div>
      {conflict && <div className="conflict-actions"><p>加载最新配置会替换当前草稿并清空新输入的密钥。不会自动覆盖服务端。</p><button type="button" disabled={op.busy} onClick={() => void loadLatest()}>加载最新配置</button></div>}
      <div className="form-actions"><button type="button" disabled={op.busy} onClick={onClose}>取消</button><button type="submit" className="primary" disabled={op.busy || conflict}>{op.busy ? '正在保存…' : base ? '保存修改' : '创建连接'}</button></div>
    </form>
  </Modal>;
}

function SecretField({ name, label, hasValue, editing, allowClear = false, required = false, value, onChange }: {
  name: 'accessToken' | 'httpSecret'; label: string; hasValue: boolean; editing: boolean; allowClear?: boolean; required?: boolean; value: SecretEdit; onChange: (value: SecretEdit) => void;
}) {
  const [visible, setVisible] = useState(false); const id = useId();
  const hint = value.mode === 'clear' ? '保存时清空此密钥。' : value.mode === 'replace' ? '保存后替换旧值，请同步更新接入应用。' : hasValue ? '已有密钥，留空保持。旧密钥不会回显。' : required ? '必填，16–4096 个可见 ASCII 字符，不含空格。' : '可选，留空不设置。';
  return <div className="secret-field"><Field label={`${label}${required ? '（必填）' : ''}`} hint={`${hint}${name === 'accessToken' && !required ? ' 新令牌需为 16–4096 个可见 ASCII 字符，不含空格。' : ''}`}><input name={name} type={visible ? 'text' : 'password'} autoComplete="new-password" autoCorrect="off" autoCapitalize="none" spellCheck={false} required={required} minLength={name === 'accessToken' ? 16 : undefined} maxLength={4096} value={value.value} onChange={e => onChange({ mode: e.target.value ? 'replace' : 'keep', value: e.target.value })} placeholder={hasValue ? '已设置，留空保持' : '输入新密钥'} /></Field><div className="secret-tools"><button type="button" aria-pressed={visible} onClick={() => setVisible(current => !current)}>{visible ? <EyeOff size={16} /> : <Eye size={16} />}{visible ? '隐藏' : '显示'}{label}</button><button type="button" onClick={() => onChange({ mode: 'replace', value: newSecret() })}><RotateCw size={16} />{editing ? '轮换' : '生成'}{label}</button>{value.value && <CopyButton text={value.value} label={`复制新${label}`} />}{editing && (value.mode !== 'keep') && <button type="button" onClick={() => { onChange({ mode: 'keep', value: '' }); setVisible(false); }}>保留原{label}</button>}</div>{editing && hasValue && allowClear && <div className="connection-check"><input id={id} name={`${name}Clear`} type="checkbox" checked={value.mode === 'clear'} onChange={e => { onChange({ mode: e.target.checked ? 'clear' : 'keep', value: '' }); setVisible(false); }} /><label htmlFor={id}>清空已保存的{label}</label></div>}</div>;
}

function DeleteConnection({ original, onClose, onDeleted }: { original: ConnectionView; onClose: () => void; onDeleted: () => void }) {
  const [target, setTarget] = useState(original); const [conflict, setConflict] = useState(false); const op = useOperation();
  return <Modal title="删除连接" onClose={onClose}><p>删除“{target.name}”及其保存的认证信息。{target.enabled ? '正在运行的连接会立即停止。' : ''}</p><p className="muted">所属账号：{target.instanceId}</p><Notice kind="error">{op.error}</Notice>{conflict && <button disabled={op.busy} onClick={() => void op.run(async () => {
    const current = (await api.connections()).find(item => item.id === target.id); if (!current) { onDeleted(); return; } setTarget(current); setConflict(false);
  })}>读取最新版本后重新确认</button>}<div className="form-actions"><button autoFocus disabled={op.busy} onClick={onClose}>取消</button><button className="danger" disabled={op.busy || conflict} onClick={() => void op.run(async () => {
    try { await api.deleteConnection(target.id, target.revision); onDeleted(); } catch (error) { if (isConflict(error)) { setConflict(true); throw new Error('配置已变更（409），请先读取最新版本，再确认删除。'); } throw error; }
  })}>{op.busy ? '正在删除…' : '确认删除'}</button></div></Modal>;
}
