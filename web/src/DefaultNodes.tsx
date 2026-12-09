// Adapted from SnowLuma-dev/packages/webui/src/components/settings/default-nodes-panel.tsx.
// Copyright (C) 2026 SnowLumaDevs. See public/licenses/SnowLuma-LICENSE.txt.
import { useEffect, useId, useRef, useState } from 'react';
import { Pencil, Plus, RefreshCw, RotateCcw, Save, Trash2 } from 'lucide-react';
import { api, ApiError } from './api';
import { ConnectionEditor } from './Connections';
import { CONNECTION_KINDS, connectionAddress, connectionDefaults, connectionFields } from './connectionModel';
import { Badge, Modal, Notice, useOperation } from './ui';
import { Button } from './tong/components/ui/button';
import { useResource } from './workspaceData';
import type { ConnectionInput, ConnectionKind, ConnectionView, DefaultConnections, DefaultConnectionsInput } from './types';
import './default-nodes.css';

type DraftNode = ConnectionView & Pick<ConnectionInput, 'accessToken' | 'httpSecret'>;
const TEMPLATE_SCOPE = 'defaults';
const kinds = ['http_api', 'http_post', 'forward_ws', 'reverse_ws'] as const;
const info = (kind: ConnectionKind) => CONNECTION_KINDS.find(item => item.kind === kind)!;
function nodeId() {
  // LAN HTTP management pages may lack randomUUID; getRandomValues works there.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64; bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function DefaultNodesPanel() {
  const resource = useResource(api.defaultConnections, true, 0);
  return <>
    <h2>默认节点配置</h2>
    <Notice kind="error">{resource.error}</Notice>
    {!resource.data && (resource.loading ? <p role="status">正在读取默认节点…</p> : <Button variant="outline" onClick={() => void resource.refresh()}>重试</Button>)}
    {resource.data && <DefaultNodesEditor initial={resource.data} onSave={api.saveDefaultConnections} />}
  </>;
}

export function DefaultNodesEditor({ initial, onSave }: { initial: DefaultConnections; onSave: (input: DefaultConnectionsInput) => Promise<DefaultConnections> }) {
  const [saved, setSaved] = useState(initial);
  const [draft, setDraft] = useState<DraftNode[]>(initial.connections);
  const [editor, setEditor] = useState<{ kind: ConnectionKind; original?: DraftNode } | null>(null);
  const [removal, setRemoval] = useState<DraftNode | null>(null);
  const [conflict, setConflict] = useState(false);
  const [message, setMessage] = useState('');
  const op = useOperation();
  const title = useId(); const errorSummary = useRef<HTMLDivElement>(null);
  const dirty = draft !== saved.connections;
  useEffect(() => { if (op.error) errorSummary.current?.focus(); }, [op.error]);

  function replace(nodes: DraftNode[]) { setDraft(nodes); op.setError(''); setMessage(''); }
  function confirmNode(input: ConnectionInput) {
    const previous = editor?.original;
    const node: DraftNode = {
      ...input, id: previous?.id ?? nodeId(), instanceId: TEMPLATE_SCOPE,
      hasAccessToken: previous?.hasAccessToken ?? false, hasHttpSecret: previous?.hasHttpSecret ?? false,
      revision: previous?.revision ?? 0, status: null,
    };
    replace(previous ? draft.map(item => item.id === previous.id ? node : item) : [...draft, node]);
    setEditor(null);
  }
  async function save() {
    await op.run(async () => {
      setMessage('');
      const connections = draft.map(node => ({
        ...connectionFields(node), id: node.id,
        ...(node.accessToken === undefined ? {} : { accessToken: node.accessToken }),
        ...(node.httpSecret === undefined ? {} : { httpSecret: node.httpSecret }),
      }));
      try {
        const confirmed = await onSave({ revision: saved.revision, connections });
        setSaved(confirmed); setDraft(confirmed.connections); setConflict(false);
        setMessage('默认节点已保存。首次生成账号配置时使用，已有账号配置不变。');
      } catch (error) {
        if (error instanceof ApiError && error.status === 409 && (error.code ?? error.message).toUpperCase() === 'ONEBOT_REVISION_CONFLICT') {
          setConflict(true);
          throw new Error('默认节点已被其他操作更新，当前草稿已保留。请重新读取最新配置后再编辑保存。');
        }
        throw error;
      }
    });
  }
  async function reload() {
    await op.run(async () => {
      const latest = await api.defaultConnections();
      setSaved(latest); setDraft(latest.connections); setConflict(false);
      setMessage('已读取最新默认节点配置。');
    });
  }
  const newFields = editor && !editor.original ? (() => {
    let suffix = 1;
    while (draft.some(node => node.name.toLowerCase() === `${info(editor.kind).title} ${suffix}`.toLowerCase())) suffix++;
    return { ...connectionDefaults(editor.kind, TEMPLATE_SCOPE), name: `${info(editor.kind).title} ${suffix}` };
  })() : undefined;

  return <div className="default-nodes">
    <p id={title} className="form-description">为首次生成配置的账号预设 OneBot 连接。每类可添加多个节点，账号继承后可独立修改。</p>
    <p className="footnote">令牌按模板原值复制；留空则不启用令牌认证。监听端口被其他账号配置占用时，从模板端口向上分配可用端口。</p>
    <form aria-labelledby={title} method="post" action="/admin/api/onebot/defaults" onSubmit={event => { event.preventDefault(); void save(); }}>
      <fieldset disabled={op.busy} aria-busy={op.busy} className="default-nodes-fields"><legend className="sr-only">默认 OneBot 节点</legend>
        {draft.length === 0 && <p className="default-nodes-empty">新账号将不创建任何默认节点。</p>}
        {kinds.map(kind => {
          const tab = info(kind); const nodes = draft.filter(node => node.kind === kind);
          return <section key={kind} aria-label={tab.title} className="default-node-section">
            <div className="default-node-heading"><h3>{tab.title} <span className="tab-count">{nodes.length}</span></h3><Button type="button" variant="ghost" size="sm" aria-label={`添加${tab.title}`} onClick={() => setEditor({ kind })}><Plus size={16} />添加</Button></div>
            {nodes.length === 0 && <p className="muted">尚未添加{tab.title}节点</p>}
            {nodes.map(node => <article key={node.id} className="default-node-card" aria-label={node.name}>
              <div className="default-node-summary"><strong>{node.name}</strong><code>{connectionAddress(node)}</code><small>{(node.accessToken === undefined ? node.hasAccessToken : !!node.accessToken) ? '已设令牌' : '无令牌'} · 心跳 {node.heartbeatSeconds}s{node.kind === 'http_post' && ` · ${(node.httpSecret === undefined ? node.hasHttpSecret : !!node.httpSecret) ? '已设签名' : '无签名'}`}</small></div>
              <div className="default-node-actions"><Badge>{node.enabled ? '已启用' : '已停用'}</Badge><label className="switch"><input name={`enabled-${node.id}`} type="checkbox" checked={node.enabled} aria-label={`启用 ${node.name}`} onChange={event => replace(draft.map(item => item.id === node.id ? { ...item, enabled: event.target.checked } : item))} /><span aria-hidden="true" /></label><Button type="button" variant="ghost" size="icon" aria-label={`编辑 ${node.name}`} onClick={() => setEditor({ kind, original: node })}><Pencil size={16} /></Button><Button type="button" variant="ghost" size="icon" aria-label={`删除 ${node.name}`} onClick={() => setRemoval(node)}><Trash2 size={16} /></Button></div>
            </article>)}
          </section>;
        })}
        <div ref={errorSummary} tabIndex={-1}><Notice kind="error">{op.error}</Notice></div>
        <Notice kind="success">{message}</Notice>
        {conflict && <p className="footnote">重新读取会替换当前草稿并清空新输入的密钥。</p>}
        <div className="default-node-footer"><Button type="submit" disabled={conflict}><Save size={16} />{op.busy ? '正在处理…' : '保存默认节点'}</Button>
          {dirty && <Button type="button" variant="ghost" onClick={() => { setDraft(saved.connections); op.setError(''); setMessage(''); }}><RotateCcw size={16} />撤销未保存修改</Button>}
          {(!dirty || conflict) && <Button type="button" variant="outline" onClick={() => void reload()}><RefreshCw size={16} />重新读取</Button>}
          {dirty && <span className="muted">有未保存修改</span>}
        </div>
      </fieldset>
    </form>
    {editor && <ConnectionEditor key={editor.original?.id ?? `new-${editor.kind}`} kind={editor.kind} original={editor.original} instances={[]} initialInstanceId={TEMPLATE_SCOPE} initialFields={newFields}
      template={{ otherNames: draft.filter(node => node.id !== editor.original?.id).map(node => node.name), accessToken: editor.original?.accessToken, httpSecret: editor.original?.httpSecret, onSubmit: confirmNode }} onSaved={() => {}} onClose={() => setEditor(null)} />}
    {removal && <Modal title="从默认配置中移除节点？" onClose={() => setRemoval(null)}><p>移除“{removal.name}”不会影响已有账号，保存默认节点后生效。</p><div className="form-actions"><Button type="button" variant="outline" autoFocus onClick={() => setRemoval(null)}>取消</Button><Button type="button" variant="destructive" onClick={() => { replace(draft.filter(node => node.id !== removal.id)); setRemoval(null); }}>移除节点</Button></div></Modal>}
  </div>;
}
