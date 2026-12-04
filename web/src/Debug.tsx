import { useEffect, useState } from 'react';
import { BookOpen, Braces, Code2, Plus, Radio, Send, Trash2, Upload } from 'lucide-react';
import { api, errorText } from './api';
import type { ActionDescriptor, InstanceStatus, OneBotResponse } from './types';
import { Badge, Empty, Field, JsonView, Modal, Notice, useOperation } from './ui';
import { Events, type LiveData } from './LogViewer';

export function parseParameters(text: string): Record<string, unknown> {
  const value: unknown = JSON.parse(text);
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new Error('参数必须是 JSON 对象。');
  return value as Record<string, unknown>;
}
export function exampleParameters(descriptor: ActionDescriptor): Record<string, unknown> {
  const example = descriptor.example;
  return example.params && typeof example.params === 'object' && !Array.isArray(example.params) ? example.params as Record<string, unknown> : example;
}
const tabs = [
  { id: 'api', title: 'API 测试', icon: Code2 }, { id: 'message', title: '消息构建', icon: Braces },
  { id: 'events', title: '实时事件', icon: Radio }, { id: 'docs', title: '接口文档', icon: BookOpen },
] as const;
type Tab = typeof tabs[number]['id'];
interface Invocation { instanceId: string; action: string; params: Record<string, unknown> }
export function Debug({ instances, live }: { instances: InstanceStatus[]; live: LiveData }) {
  const [tab, setTab] = useState<Tab>('api'); const [catalog, setCatalog] = useState<ActionDescriptor[]>([]); const [catalogError, setCatalogError] = useState(''); const [catalogLoading, setCatalogLoading] = useState(true);
  const [instanceId, setInstanceId] = useState(''); const [action, setAction] = useState(''); const [params, setParams] = useState('{}');
  const [response, setResponse] = useState<{ payload: OneBotResponse; elapsed: number; action: string; instanceId: string } | null>(null); const [history, setHistory] = useState<Invocation[]>([]);
  const [pending, setPending] = useState<Invocation | null>(null); const op = useOperation();
  const chosenId = instanceId || instances[0]?.id || '';
  const descriptor = catalog.find(d => d.action === action);
  const selected = instances.find(i => i.id === chosenId);
  async function loadCatalog() { setCatalogLoading(true); try { setCatalog(await api.catalog()); setCatalogError(''); } catch (e) { setCatalogError(errorText(e)); } finally { setCatalogLoading(false); } }
  useEffect(() => { void loadCatalog(); }, []);
  function fill(d: ActionDescriptor) { setAction(d.action); setParams(JSON.stringify(exampleParameters(d), null, 2)); op.setError(''); setTab('api'); }
  async function execute(invocation: Invocation) {
    await op.run(async () => {
      if (!catalog.some(d => d.action === invocation.action)) throw new Error('该操作未出现在后端能力目录中。');
      const start = performance.now(); const payload = await api.call(invocation.instanceId, invocation.action, invocation.params);
      setResponse({ payload, elapsed: Math.round(performance.now() - start), action: invocation.action, instanceId: invocation.instanceId });
      setHistory(items => [invocation, ...items].slice(0, 8)); setPending(null);
    });
  }
  function requestCall(invocation: Invocation) {
    if (!invocation.instanceId) { op.setError('请先创建并选择实例。'); return; }
    // Sending and all non-read operations require a deliberate review step.
    if (!/^(get_|can_)/.test(invocation.action)) setPending(invocation);
    else void execute(invocation);
  }
  return <><div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>调试工作台</h1><p>从当前服务提供的能力出发，构建请求并观察真实响应。</p></div><div className="debug-account"><Field label="当前实例"><select value={chosenId} onChange={e => setInstanceId(e.target.value)}><option value="" disabled>请选择实例</option>{instances.map(i => <option key={i.id} value={i.id}>{i.displayName} {i.uin || ''}</option>)}</select></Field>{selected && <Badge tone={selected.online ? 'good' : 'warn'}>{selected.online ? '在线' : '未在线'}</Badge>}</div></div>
    <div className="tabs" role="tablist" aria-label="调试工具">{tabs.map((t, index) => <button key={t.id} id={`tab-${t.id}`} role="tab" aria-selected={tab === t.id} aria-controls={`panel-${t.id}`} tabIndex={tab === t.id ? 0 : -1} onClick={() => setTab(t.id)} onKeyDown={e => {
      const next = e.key === 'ArrowRight' ? (index + 1) % tabs.length : e.key === 'ArrowLeft' ? (index + tabs.length - 1) % tabs.length : e.key === 'Home' ? 0 : e.key === 'End' ? tabs.length - 1 : -1;
      if (next >= 0) { e.preventDefault(); setTab(tabs[next].id); document.getElementById(`tab-${tabs[next].id}`)?.focus(); }
    }}><t.icon size={18} />{t.title}</button>)}</div>
    <Notice kind="error">{catalogError && <>{catalogError} <button className="small" onClick={() => void loadCatalog()}>重新读取目录</button></>}</Notice>
    {!catalogLoading && !catalogError && !catalog.length && <Notice>后端尚未提供可调用能力；收到目录后才会显示操作。</Notice>}
    <Notice kind="error">{op.error}</Notice>
    <section id="panel-api" role="tabpanel" aria-labelledby="tab-api" hidden={tab !== 'api'} tabIndex={0}>
      <div className="debug-columns"><div className="panel"><div className="panel-title"><h2>请求</h2><Badge>{catalog.length} 项可用能力</Badge></div><form onSubmit={e => { e.preventDefault(); try { requestCall({ instanceId: chosenId, action, params: parseParameters(params) }); } catch (err) { op.setError(errorText(err)); } }}>
        <Field label="接口操作"><select required value={action} onChange={e => { const d = catalog.find(item => item.action === e.target.value); if (d) fill(d); }}><option value="">{catalogLoading ? '正在读取能力目录…' : '选择接口'}</option>{catalog.map(d => <option key={d.action} value={d.action}>{d.action}</option>)}</select></Field>
        {descriptor && <p className="muted">{descriptor.description}</p>}<Field label="参数 JSON" hint="“试一下”和示例只填入参数；点击执行才会发起调用。"><textarea className="code-input" spellCheck={false} rows={13} value={params} onChange={e => setParams(e.target.value)} required /></Field><div className="request-actions"><button type="button" disabled={!descriptor} onClick={() => descriptor && setParams(JSON.stringify(exampleParameters(descriptor), null, 2))}>填入示例</button><button className="primary" disabled={op.busy || !chosenId || !descriptor}>{op.busy ? '正在执行…' : '执行请求'}</button></div></form>
        {!!history.length && <details className="call-history"><summary>本次会话调用历史（{history.length}）</summary>{history.map((h, index) => <button key={index} className="history-item" onClick={() => { setInstanceId(h.instanceId); setAction(h.action); setParams(JSON.stringify(h.params, null, 2)); }}>{h.action}<span>填回参数</span></button>)}</details>}
      </div><ResponsePanel response={response} /></div>
    </section>
    <section id="panel-message" role="tabpanel" aria-labelledby="tab-message" hidden={tab !== 'message'} tabIndex={0}><MessageBuilder catalog={catalog} instanceId={chosenId} busy={op.busy} onCall={requestCall} /><ResponsePanel response={response} compact /></section>
    <section id="panel-events" role="tabpanel" aria-labelledby="tab-events" hidden={tab !== 'events'} tabIndex={0}><Events instances={instances} live={live} /></section>
    <section id="panel-docs" role="tabpanel" aria-labelledby="tab-docs" hidden={tab !== 'docs'} tabIndex={0}><CatalogDocs catalog={catalog} onTry={fill} /></section>
    {pending && <Modal title={pending.action.startsWith('send_') ? '确认发送消息' : '确认执行操作'} wide onClose={() => setPending(null)}><p>实例：<strong>{instances.find(i => i.id === pending.instanceId)?.displayName ?? pending.instanceId}</strong></p><p>操作：<code>{pending.action}</code></p><JsonView value={pending.params} /><Notice kind="warning">此操作会产生实际影响。网络超时可能无法确定执行结果，请先检查事件与 QQ 日志，再决定是否重试。</Notice><Notice kind="error">{op.error}</Notice><div className="form-actions"><button autoFocus disabled={op.busy} onClick={() => setPending(null)}>返回修改</button><button className="primary" disabled={op.busy} onClick={() => void execute(pending)}>{op.busy ? '正在执行…' : '确认执行'}</button></div></Modal>}
  </>;
}
function ResponsePanel({ response, compact = false }: { response: { payload: OneBotResponse; elapsed: number; action: string; instanceId: string } | null; compact?: boolean }) {
  return <div className={`panel response-panel ${compact ? 'compact' : ''}`}><div className="panel-title"><h2>响应</h2>{response && <><Badge tone={response.payload.retcode === 0 ? 'good' : 'bad'}>{response.payload.status} · {response.payload.retcode}</Badge><span className="muted">{response.elapsed} ms</span></>}</div>{response ? <><p className="muted">{response.action} · {response.instanceId}</p><JsonView value={response.payload} />{/outcome_unknown/.test(response.payload.message ?? '') && <Notice kind="warning">执行结果未知。请检查日志后再决定是否重试，避免重复发送。</Notice>}</> : <Empty title="等待执行结果">选择接口并执行，响应将出现在这里。</Empty>}</div>;
}
function CatalogDocs({ catalog, onTry }: { catalog: ActionDescriptor[]; onTry: (descriptor: ActionDescriptor) => void }) {
  const [search, setSearch] = useState(''); const filtered = catalog.filter(d => `${d.action} ${d.description}`.toLowerCase().includes(search.toLowerCase()));
  return <><div className="toolbar"><Field label="搜索接口"><input type="search" placeholder="操作名称或说明" value={search} onChange={e => setSearch(e.target.value)} /></Field><span className="muted">仅显示当前后端的能力目录；运行时可能返回不支持。</span></div><div className="catalog-list">{filtered.map(d => <article className="panel api-doc" key={d.action}><div className="panel-title"><h2><code>{d.action}</code></h2><button onClick={() => onTry(d)}>试一下</button></div><p>{d.description}</p><div className="doc-grid"><div><h3>参数约定</h3>{Object.keys(d.parameters).length ? <dl className="parameter-list">{Object.entries(d.parameters).map(([key, value]) => <div key={key}><dt><code>{key}</code></dt><dd>{typeof value === 'string' ? value : JSON.stringify(value)}</dd></div>)}</dl> : <p className="muted">无需参数</p>}</div><div><h3>请求示例</h3><JsonView value={d.example} /></div></div><details><summary>返回结构</summary><JsonView value={d.returns} /></details></article>)}</div>{!filtered.length && <Empty title="未找到接口">尝试其他关键词，或确认服务端能力目录已加载。</Empty>}</>;
}

type Segment = { id: string; type: 'text' | 'at' | 'face' | 'image' | 'reply'; value: string };
export function messageParams(target: string, targetId: string, segments: Segment[]) {
  if (!/^[1-9]\d*$/.test(targetId) || BigInt(targetId) > 9223372036854775807n) throw new Error('请输入有效的正整数 QQ 号或群号。');
  if (!segments.length || segments.some(s => !s.value.trim())) throw new Error('消息段不能为空。');
  return { [target === 'group' ? 'group_id' : 'user_id']: targetId, message: segments.map(s => ({ type: s.type, data: { [({ text: 'text', at: 'qq', face: 'id', image: 'file', reply: 'id' })[s.type]]: s.value } })) };
}
function MessageBuilder({ catalog, instanceId, busy, onCall }: { catalog: ActionDescriptor[]; instanceId: string; busy: boolean; onCall: (value: Invocation) => void }) {
  const [target, setTarget] = useState('private'); const [targetId, setTargetId] = useState(''); const [segments, setSegments] = useState<Segment[]>([{ id: 'initial', type: 'text', value: '' }]); const [error, setError] = useState('');
  const specific = target === 'group' ? 'send_group_msg' : 'send_private_msg'; const action = catalog.some(d => d.action === specific) ? specific : catalog.some(d => d.action === 'send_msg') ? 'send_msg' : '';
  function build() { const params = messageParams(target, targetId, segments); return action === 'send_msg' ? { ...params, message_type: target } : params; }
  let preview: unknown; try { preview = { action, params: build() }; } catch { preview = { action, target: targetId || '待填写', message: segments.map(({ type, value }) => ({ type, value })) }; }
  return <div className="debug-columns"><form className="panel" onSubmit={e => { e.preventDefault(); try { setError(''); if (!action) throw new Error('后端未提供对应的消息发送能力。'); onCall({ instanceId, action, params: build() }); } catch (err) { setError(errorText(err)); } }}><div className="panel-title"><h2>构建消息</h2><Badge>{action || '发送不可用'}</Badge></div><div className="two-fields"><Field label="发送到"><select value={target} onChange={e => setTarget(e.target.value)}><option value="private">私聊</option><option value="group">群聊</option></select></Field><Field label={target === 'group' ? '群号' : 'QQ 号'}><input required inputMode="numeric" pattern="[1-9][0-9]*" value={targetId} onChange={e => setTargetId(e.target.value)} /></Field></div>
    <div className="message-segments">{segments.map((segment, index) => <div className="segment" key={segment.id}><div className="segment-heading"><Field label={`消息段 ${index + 1} 类型`}><select value={segment.type} onChange={e => setSegments(items => items.map(s => s.id === segment.id ? { ...s, type: e.target.value as Segment['type'], value: '' } : s))}><option value="text">文本</option><option value="at">提及</option><option value="face">QQ 表情</option><option value="image">图片</option><option value="reply">回复</option></select></Field><div className="actions"><button type="button" className="small" disabled={index === 0} aria-label={`上移消息段 ${index + 1}`} onClick={() => setSegments(items => { const next = items.slice(); [next[index - 1], next[index]] = [next[index], next[index - 1]]; return next; })}>上移</button><button type="button" className="icon-button" aria-label={`删除消息段 ${index + 1}`} onClick={() => setSegments(items => items.filter(s => s.id !== segment.id))}><Trash2 size={16} /></button></div></div><Field label={({ text: '文本内容', at: '提及 QQ（或 all）', face: '表情 ID', image: '图片地址 / 文件标识', reply: '回复消息 ID' })[segment.type]}>{segment.type === 'text' ? <textarea required rows={3} value={segment.value} onChange={e => setSegments(items => items.map(s => s.id === segment.id ? { ...s, value: e.target.value } : s))} /> : <input required value={segment.value} onChange={e => setSegments(items => items.map(s => s.id === segment.id ? { ...s, value: e.target.value } : s))} />}</Field>{segment.type === 'image' && <ImageUpload onUploaded={file => setSegments(items => items.map(s => s.id === segment.id ? { ...s, value: file } : s))} />}</div>)}</div><button type="button" disabled={segments.length >= 32} onClick={() => setSegments(items => [...items, { id: crypto.randomUUID(), type: 'text', value: '' }])}><Plus size={16} />添加消息段</button><p className="muted">图片地址仅作为参数交给服务端，不会在此预览或自动请求。具体消息段支持情况以运行时响应为准。</p><Notice kind="error">{error}</Notice><div className="form-actions"><button className="primary" disabled={busy || !action || !instanceId}><Send size={16} />检查并发送</button></div></form><div className="panel"><div className="panel-title"><h2>请求预览</h2></div><JsonView value={preview} /><Notice>构建或切换消息类型不会发送请求。发送前将再次展示目标和参数。</Notice></div></div>;
}

function ImageUpload({ onUploaded }: { onUploaded: (file: string) => void }) {
  const [file, setFile] = useState<File | null>(null);
  const [status, setStatus] = useState(''); const op = useOperation();
  return <div className="image-upload"><Field label="选择本地图片" hint="PNG、JPEG、GIF、WEBP，最大 512 KiB。上传仅准备文件，不发送 QQ 消息。"><input type="file" accept="image/png,image/jpeg,image/gif,image/webp" onChange={e => { setFile(e.target.files?.[0] ?? null); setStatus(''); }} /></Field><button type="button" disabled={!file || op.busy} onClick={() => void op.run(async () => {
    if (!file || file.size === 0 || file.size > 512 * 1024) throw new Error('请选择不超过 512 KiB 的图片。');
    if (!['image/png', 'image/jpeg', 'image/gif', 'image/webp'].includes(file.type)) throw new Error('只支持 PNG、JPEG、GIF 和 WEBP 图片。');
    const result = await api.upload(file); onUploaded(result.file); setStatus(`已准备 ${result.mediaType}，${result.size} 字节。尚未发送。`);
  })}><Upload size={16} />{op.busy ? '正在上传…' : '上传并填入图片'}</button><Notice kind="error">{op.error}</Notice><Notice kind="success">{status}</Notice></div>;
}
