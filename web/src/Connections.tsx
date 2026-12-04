import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { Cable, Eye, EyeOff, Pencil, Plus, RefreshCw, RotateCw, Trash2 } from 'lucide-react';
import { api, ApiError, errorText, statusError } from './api';
import { stateName } from './Accounts';
import { isForwardListener, nodeAvailable } from './nodeStatus';
import { Badge, CopyButton, Empty, Field, Modal, Notice, useOperation } from './ui';
import { CONNECTION_KINDS, connectionAddress, connectionDefaults, connectionFields, createConnectionInput, isListener, newSecret, validateConnection, type SecretEdit } from './connectionModel';
import type { ConnectionFields, ConnectionKind, ConnectionView, InstanceStatus, NodeStatus } from './types';

const conflictText = '配置已被其他操作更新（409）。当前编辑已保留，请读取最新配置后核对再保存。';
const isConflict = (error: unknown) => error instanceof ApiError && error.status === 409 && (error.code ?? error.message).toUpperCase() === 'ONEBOT_REVISION_CONFLICT';
function runtimeAvailable(connection: ConnectionView) { return connection.status?.state === 'connected' || connection.status?.state === 'listening'; }
function savedMessage(connection: ConnectionView) {
  return connection.status?.state === 'error' || connection.status?.error ? `“${connection.name}”配置已保存，但连接运行异常，请查看卡片中的错误信息。` :
    `“${connection.name}”配置已保存${connection.enabled ? '并立即应用' : '，当前未启用'}。`;
}

export function Connections({ instances, nodes = [], nodeError = '', onChanged, children }: { instances: InstanceStatus[]; nodes?: NodeStatus[]; nodeError?: string; onChanged?: () => void; children?: ReactNode }) {
  const [items, setItems] = useState<ConnectionView[]>([]); const [loading, setLoading] = useState(true); const [loadError, setLoadError] = useState('');
  const [kind, setKind] = useState<ConnectionKind>('http_api'); const [account, setAccount] = useState('');
  const [editor, setEditor] = useState<{ kind: ConnectionKind; original?: ConnectionView } | null>(null);
  const [deleting, setDeleting] = useState<ConnectionView | null>(null); const [message, setMessage] = useState(''); const [toggleError, setToggleError] = useState('');
  const [busyId, setBusyId] = useState(''); const mutation = useRef(false); const requestSequence = useRef(0); const active = useRef(true);
  const refresh = useCallback(async () => {
    const sequence = ++requestSequence.current;
    try { const data = await api.connections(); if (active.current && sequence === requestSequence.current) { setItems(data); setLoadError(''); } }
    catch (error) { if (active.current && sequence === requestSequence.current) setLoadError(errorText(error)); }
    finally { if (active.current) setLoading(false); }
  }, []);
  useEffect(() => {
    active.current = true; void refresh();
    const timer = setInterval(() => { if (document.visibilityState === 'visible' && !mutation.current) void refresh(); }, 5000);
    return () => { active.current = false; ++requestSequence.current; clearInterval(timer); };
  }, [refresh]);
  function updateSaved(saved: ConnectionView) {
    ++requestSequence.current;
    setItems(current => current.some(c => c.id === saved.id) ? current.map(c => c.id === saved.id ? saved : c) : [...current, saved]);
    setMessage(savedMessage(saved)); setToggleError(''); onChanged?.();
  }
  async function toggle(item: ConnectionView) {
    if (mutation.current) return;
    mutation.current = true; ++requestSequence.current; setBusyId(item.id); setToggleError(''); setMessage('');
    try { updateSaved(await api.updateConnection(item.id, { ...connectionFields(item), enabled: !item.enabled, revision: item.revision })); }
    catch (error) { setToggleError(isConflict(error) ? '连接配置已变更（409），请刷新列表后重新操作。未自动重试启停。' : errorText(error)); }
    finally { mutation.current = false; setBusyId(''); }
  }
  const scoped = items.filter(item => !account || item.instanceId === account);
  const shown = scoped.filter(item => item.kind === kind);
  const info = CONNECTION_KINDS.find(item => item.kind === kind)!;
  return <>
    <div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>OneBot 连接</h1><p>为每个账号配置独立连接；同一账号可以创建多个连接。</p></div><button className="primary" disabled={items.length >= 32} onClick={() => setEditor({ kind })}><Plus size={18} />新增连接</button></div>
    {items.length >= 32 && <Notice kind="warning">已达到 32 个连接上限，请删除不需要的连接后再新增。</Notice>}
    <search className="toolbar connections-toolbar" aria-label="筛选连接"><Field label="所属账号"><select name="accountFilter" value={account} onChange={e => setAccount(e.target.value)}><option value="">全部账号</option>{instances.map(instance => <option key={instance.id} value={instance.id}>{instance.displayName} {instance.uin || ''}</option>)}</select></Field><button disabled={!!busyId} onClick={() => void refresh()}><RefreshCw size={16} />刷新连接</button><span className="count">{scoped.length} 个连接 · {scoped.filter(item => item.enabled).length} 个已启用</span></search>
    <div className="tabs connection-tabs" role="tablist" aria-label="连接类型">{CONNECTION_KINDS.map((item, index) => <button key={item.kind} id={`connection-tab-${item.kind}`} role="tab" aria-selected={kind === item.kind} aria-controls={`connection-panel-${item.kind}`} tabIndex={kind === item.kind ? 0 : -1} onClick={() => setKind(item.kind)} onKeyDown={e => {
      const next = e.key === 'ArrowRight' ? (index + 1) % 4 : e.key === 'ArrowLeft' ? (index + 3) % 4 : e.key === 'Home' ? 0 : e.key === 'End' ? 3 : -1;
      if (next >= 0) { e.preventDefault(); setKind(CONNECTION_KINDS[next].kind); document.getElementById(`connection-tab-${CONNECTION_KINDS[next].kind}`)?.focus(); }
    }}>{item.title}<span className="tab-count">{scoped.filter(c => c.kind === item.kind).length}</span></button>)}</div>
    <Notice kind="error">{loadError}</Notice><Notice kind="error">{toggleError}</Notice><Notice>{message}</Notice>
    {CONNECTION_KINDS.map(item => <section key={item.kind} id={`connection-panel-${item.kind}`} role="tabpanel" aria-labelledby={`connection-tab-${item.kind}`} hidden={kind !== item.kind}>
      {kind === item.kind && <><p className="connection-description">{info.description}</p>{loading && !items.length ? <div className="loading">正在读取连接配置…</div> : !shown.length ? <Empty title={`尚无${info.title}连接`}>{instances.length ? '点击“新增连接”配置账号与地址。新连接默认关闭，保存后可随时启用。' : '请先在“账号与实例”创建账号实例，再添加连接。'}</Empty> :
        <div className="connection-grid">{shown.map(connection => <ConnectionCard key={connection.id} item={connection} account={instances.find(i => i.id === connection.instanceId)} busy={!!busyId} onToggle={() => void toggle(connection)} onEdit={() => setEditor({ kind, original: connection })} onDelete={() => setDeleting(connection)} />)}</div>}</>}
    </section>)}
    <p className="footnote">保存立即生效。连接使用 OneBot 数组消息格式。配置启用状态与实际连接状态分别显示。</p>
    <LegacyNodes nodes={nodes} instances={instances} error={nodeError} />
    {children && <details className="connection-diagnostics" open><summary>签名服务与账号认证状态</summary>{children}</details>}
    {editor && <ConnectionEditor key={editor.original?.id ?? `new-${editor.kind}`} kind={editor.kind} original={editor.original} instances={instances} initialInstanceId={account || instances[0]?.id || ''} onClose={() => setEditor(null)} onSaved={saved => { updateSaved(saved); setKind(saved.kind); setEditor(null); }} />}
    {deleting && <DeleteConnection original={deleting} onClose={() => setDeleting(null)} onDeleted={() => { ++requestSequence.current; setItems(current => current.filter(item => item.id !== deleting.id)); setMessage(`“${deleting.name}”已删除。`); setDeleting(null); onChanged?.(); }} />}
  </>;
}

function ConnectionCard({ item, account, busy, onToggle, onEdit, onDelete }: { item: ConnectionView; account?: InstanceStatus; busy: boolean; onToggle: () => void; onEdit: () => void; onDelete: () => void }) {
  const switchId = useId(); const address = connectionAddress(item); const state = item.status?.state;
  return <article className="connection-card panel">
    <header className="connection-card-heading"><div className="connection-symbol"><Cable size={22} aria-hidden="true" /></div><div><h2>{item.name}</h2><p>{account?.displayName ?? item.instanceId}{account?.uin ? ` · ${account.uin}` : ''}</p></div></header>
    <div className="connection-state-row"><div><span>配置</span><Badge tone={item.enabled ? 'good' : 'neutral'}>{item.enabled ? '已启用' : '已停用'}</Badge></div><div><span>实际连接</span><Badge tone={runtimeAvailable(item) ? 'good' : state === 'error' ? 'bad' : 'neutral'}>{state ? stateName(state) : '尚未报告'}</Badge></div></div>
    <div className="connection-address"><span className="muted">{item.kind === 'http_api' ? 'API 基础地址' : isListener(item.kind) ? '监听地址' : '目标地址'}</span><code>{address || '尚未配置'}</code>{address && <CopyButton text={address} label="复制地址" />}</div>
    {item.kind === 'http_api' && <p className="footnote">调用时在基础地址后加接口名，例如 get_status。</p>}
    {item.kind === 'forward_ws' && state === 'listening' && <p className="footnote">当前为监听状态；服务端未提供客户端数量，不代表已有客户端连接。</p>}
    {isListener(item.kind) && ['0.0.0.0', '::'].includes(item.host) && <p className="footnote">监听所有网卡。其他设备连接时，请使用此服务器的实际 IP 地址。</p>}
    {isListener(item.kind) && <p className="footnote">Docker 部署需映射此端口；容器内监听 0.0.0.0 或 ::，外部使用宿主地址与映射端口。</p>}
    <dl className="connection-facts"><div><dt>访问令牌</dt><dd>{item.hasAccessToken ? '已设置' : '未设置'}</dd></div>{item.kind === 'http_post' && <div><dt>HTTP 签名密钥</dt><dd>{item.hasHttpSecret ? '已设置' : '未设置'}</dd></div>}<div><dt>心跳 / 重连 / 超时</dt><dd>{item.heartbeatSeconds}s / {item.reconnectSeconds}s / {item.requestTimeoutSeconds}s</dd></div><div><dt>上报自身消息</dt><dd>{item.reportSelfMessage ? '开启' : '关闭'}</dd></div><div><dt>已发送 / 失败 / 丢失</dt><dd>{String(item.status?.sent ?? 0)} / {String(item.status?.failures ?? 0)} / {String(item.status?.lost ?? 0)}</dd></div></dl>
    {item.status?.error && <Notice kind="error">{statusError(item.status.error)}</Notice>}
    <footer className="connection-card-actions"><div className="inline-enable"><input id={switchId} type="checkbox" checked={item.enabled} disabled={busy} onChange={onToggle} /><label htmlFor={switchId}>启用 {item.name}</label></div><button className="small" disabled={busy} onClick={onEdit}><Pencil size={15} />编辑</button><button className="small danger-text" disabled={busy} onClick={onDelete}><Trash2 size={15} />删除</button></footer>
  </article>;
}

export function LegacyNodes({ nodes, instances, error }: { nodes: NodeStatus[]; instances: InstanceStatus[]; error: string }) {
  // Legacy IDs are explicit backend IDs, never inferred from missing editable views.
  const legacy = nodes.filter(node => CONNECTION_KINDS.some(kind => kind.kind === node.id) || node.id?.startsWith('forward:'));
  return <section className="legacy-nodes" aria-label="旧环境变量节点（只读）"><h2 className="section-title">旧环境变量节点 <Badge>Legacy · 只读</Badge></h2><p className="muted">这些节点由服务端环境变量配置，独立于上方网页连接；修改需要更新服务端配置。</p><Notice kind="error">{error}</Notice>{!legacy.length ? <p className="muted">尚无旧节点状态。</p> : <div className="node-grid">{legacy.map(node => <article className="panel" key={node.id}><div className="panel-title"><h3>{CONNECTION_KINDS.find(kind => kind.kind === node.transport)?.title ?? String(node.transport ?? node.id)}</h3><Badge tone={nodeAvailable(node) ? 'good' : node.state === 'error' ? 'bad' : 'neutral'}>{stateName(node.state ?? '未报告')}</Badge></div><dl className="detail-list"><div><dt>所属账号</dt><dd>{instances.find(i => i.id === node.instanceId)?.displayName ?? node.instanceId ?? (isForwardListener(node) ? '全局入口（按实例路由）' : '未绑定')}</dd></div><div><dt>节点标识</dt><dd>{node.id}</dd></div><div><dt>发送 / 失败 / 丢失</dt><dd>{String(node.sent ?? 0)} / {String(node.failures ?? 0)} / {String(node.lost ?? 0)}</dd></div></dl>{node.error && <Notice kind="error">{statusError(node.error)}</Notice>}</article>)}</div>}</section>;
}

export function ConnectionEditor({ kind, original, instances, initialInstanceId, onClose, onSaved }: {
  kind: ConnectionKind; original?: ConnectionView; instances: InstanceStatus[]; initialInstanceId: string;
  onClose: () => void; onSaved: (saved: ConnectionView) => void;
}) {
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
      <p id={formTitle} className="muted">{base ? '保存后立即应用修改。连接类型创建后不可更改。' : '新连接默认停用。填写配置后，可勾选启用或稍后从卡片开启。'}</p>
      <fieldset disabled={op.busy}><legend>基本配置</legend>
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
      <fieldset disabled={op.busy}><legend>连接行为</legend>
        <Field label="心跳间隔（秒）"><input name="heartbeatSeconds" type="number" min={5} max={3600} step={1} required value={fields.heartbeatSeconds || ''} onChange={e => set('heartbeatSeconds', Number(e.target.value))} /></Field>
        <Field label="重连间隔（秒）"><input name="reconnectSeconds" type="number" min={1} max={300} step={1} required value={fields.reconnectSeconds || ''} onChange={e => set('reconnectSeconds', Number(e.target.value))} /></Field>
        <Field label="请求超时（秒）"><input name="requestTimeoutSeconds" type="number" min={1} max={120} step={1} required value={fields.requestTimeoutSeconds || ''} onChange={e => set('requestTimeoutSeconds', Number(e.target.value))} /></Field>
        <div className="connection-check"><input id={selfId} name="reportSelfMessage" type="checkbox" checked={fields.reportSelfMessage} onChange={e => set('reportSelfMessage', e.target.checked)} /><label htmlFor={selfId}>上报自身消息</label></div><p className="footnote">消息格式：OneBot 消息段数组。</p>
      </fieldset>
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
