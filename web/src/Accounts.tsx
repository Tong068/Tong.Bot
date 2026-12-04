import { useEffect, useState } from 'react';
import { Download, LogOut, Pencil, Play, Plus, QrCode, RefreshCw, Square, Upload, Users } from 'lucide-react';
import { api, download, errorText, statusError } from './api';
import { Badge, Empty, Field, Modal, Notice, useOperation } from './ui';
import { PROFILES, type InstanceStatus, type MigrationPreview, type NodeStatus } from './types';

const stateNames: Record<string, string> = {
  online: '在线', offline: '离线', stopped: '已停止', logged_out: '已退出登录',
  starting: '启动中', connecting: '连接中', connected: '已连接', disconnected: '连接已断开',
  qr_pending: '等待扫码', waiting_scan: '等待扫码', waiting_confirm: '等待手机确认',
  logging_in: '登录中', restoring: '恢复登录态中', reconnecting: '重连中',
  disabled: '未启用', listening: '监听中 · 可用', error: '运行异常',
};
export function stateName(value: string) { return stateNames[value] ?? value; }
export function deviceEditable(instance: InstanceStatus) {
  return !instance.device.bound && !instance.online && !instance.connected && ['offline', 'stopped', 'logged_out', 'error'].includes(instance.state);
}
export function signMissing(instance: InstanceStatus, nodes: NodeStatus[]) {
  return instance.signConfigured === false || /SIGN.*(NOT_CONFIGURED|MISSING)|SIGN_NOT_SET/i.test(instance.error ?? '') || nodes.some(node => /sign/i.test(String(node.kind ?? node.type ?? node.id ?? '')) && node.configured === false);
}
export function Accounts({ instances, nodes, refresh, loading }: { instances: InstanceStatus[]; nodes: NodeStatus[]; refresh: () => Promise<void>; loading: boolean }) {
  const [search, setSearch] = useState(''); const [only, setOnly] = useState('all');
  const [modal, setModal] = useState<{ mode: 'create' | 'edit' | 'qr' | 'export' | 'import' | 'stop' | 'logout'; id?: string } | null>(null);
  const [success, setSuccess] = useState(''); const op = useOperation();
  const selected = instances.find(item => item.id === modal?.id);
  const filtered = instances.filter(item => (only === 'all' || (only === 'online' ? item.online : !item.online)) && `${item.displayName} ${item.nickname} ${item.uin} ${item.id}`.toLowerCase().includes(search.toLowerCase()));
  const done = async (message: string) => { setModal(null); setSuccess(message); await refresh(); };
  return <>
    <div className="page-heading"><div><h1 id="page-title" tabIndex={-1}>账号与实例</h1><p>让每个账号的连接、设备和登录状态清晰可见。</p></div><div className="actions"><button onClick={() => setModal({ mode: 'import' })}><Upload size={17} />导入登录态</button><button className="primary" onClick={() => setModal({ mode: 'create' })}><Plus size={18} />创建实例</button></div></div>
    <div className="account-overview"><div className="overview-symbol"><Users size={28} /></div><div><strong>{instances.filter(i => i.online).length}<span> / {instances.length}</span></strong><p>账号在线</p></div><div className="overview-note">协议连接、签名健康与 OneBot 状态分别报告。<br />新实例创建后，从“启动 / 登录”开始。</div></div>
    <Notice kind="success">{success}</Notice><Notice kind="error">{op.error}</Notice>
    <div className="toolbar"><Field label="查找账号"><input type="search" value={search} placeholder="名称、QQ 号或实例 ID" onChange={e => setSearch(e.target.value)} /></Field><Field label="账号状态"><select value={only} onChange={e => setOnly(e.target.value)}><option value="all">全部账号</option><option value="online">在线</option><option value="offline">未在线</option></select></Field><button disabled={loading} onClick={() => void refresh()}><RefreshCw size={16} />刷新</button><span className="count">{filtered.length} 个实例</span></div>
    {loading && !instances.length ? <div className="loading">正在载入账号…</div> : !filtered.length ? <Empty title={instances.length ? '没有符合条件的账号' : '创建你的第一个实例'}>{instances.length ? '调整搜索或状态筛选后重试。' : '选择 Linux 或 macOS 协议，设置设备名称，然后使用手机 QQ 扫码登录。'}</Empty> :
      <div className="account-list">{filtered.map(item => <article className="account-card" key={item.id}>
        <header><div className="account-avatar" aria-hidden="true">{(item.nickname || item.displayName).slice(0, 1)}</div><div className="account-name"><h2>{item.displayName}</h2><p>{item.uin ? `${item.nickname || 'QQ'} · ${item.uin}` : '尚未绑定 QQ 账号'}</p></div><Badge tone={item.online ? 'good' : item.error ? 'bad' : 'neutral'}>{stateName(item.state)}</Badge></header>
        <div className="connection-strip"><div><span>QQ 连接</span><Badge tone={item.online ? 'good' : item.connected ? 'warn' : 'neutral'}>{item.online ? '已登录' : item.connected ? '已连接 · 未登录' : '未连接'}</Badge></div><div><span>签名服务</span><Badge tone={item.signHealthy ? 'good' : signMissing(item, nodes) ? 'warn' : 'neutral'}>{signMissing(item, nodes) ? '配置缺失' : item.signHealthy ? '健康' : '未就绪'}</Badge></div><div><span>OneBot</span><Badge tone={item.oneBotAvailable || item.oneBotConnected ? 'good' : 'neutral'}>{item.oneBotState ? stateName(item.oneBotState) : item.oneBotConnected === false ? '未连接' : '未报告'}</Badge></div></div>
        <dl className="account-details"><div><dt>协议</dt><dd>{PROFILES.find(p => p.value === item.profile)?.label ?? item.profile}</dd></div><div><dt>设备</dt><dd>{item.device.name} <span className="muted">{item.device.bound ? '已绑定' : '未绑定'}</span></dd></div><div><dt>登录票据</dt><dd>{item.hasTickets ? '已保存' : '无票据'} / {item.tokenReady ? '认证就绪' : '未就绪'}</dd></div></dl>
        {item.error && <div className="inline-error">{statusError(item.error)}</div>}
        <footer className="account-actions"><button className="primary small" disabled={op.busy || item.online || ['starting', 'connecting', 'reconnecting', 'qr_pending'].includes(item.state)} onClick={() => void op.run(async () => { await api.command(item.id, 'start'); await refresh(); setModal({ mode: 'qr', id: item.id }); })}><Play size={15} />启动 / 登录</button><button className="small" onClick={() => setModal({ mode: 'qr', id: item.id })}><QrCode size={16} />二维码</button><button className="small" onClick={() => setModal({ mode: 'edit', id: item.id })}><Pencil size={15} />配置</button><button className="small" onClick={() => setModal({ mode: 'export', id: item.id })}><Download size={15} />导出</button><button className="small" disabled={['offline', 'stopped'].includes(item.state)} onClick={() => setModal({ mode: 'stop', id: item.id })}><Square size={14} />停止</button><button className="small danger-text" onClick={() => setModal({ mode: 'logout', id: item.id })}><LogOut size={15} />退出 QQ</button></footer>
      </article>)}</div>}
    {modal?.mode === 'create' && <InstanceEditor onClose={() => setModal(null)} onDone={() => done('实例已创建，可以启动登录。')} />}
    {modal?.mode === 'edit' && selected && <InstanceEditor instance={selected} onClose={() => setModal(null)} onDone={() => done('实例配置已保存。')} />}
    {modal?.mode === 'qr' && selected && <QrLogin instance={selected} onClose={() => setModal(null)} refresh={refresh} />}
    {modal?.mode === 'export' && selected && <ExportState instance={selected} onClose={() => setModal(null)} onDone={() => done('加密登录态已下载。')} />}
    {modal?.mode === 'import' && <ImportState instances={instances} onClose={() => setModal(null)} onDone={() => done('登录态已导入。请确认源实例停止后再启动目标。')} />}
    {(modal?.mode === 'stop' || modal?.mode === 'logout') && selected && <CommandConfirm command={modal.mode} instance={selected} onClose={() => setModal(null)} onDone={() => done(modal.mode === 'stop' ? '实例已停止。' : '已退出 QQ 并清除登录票据。')} />}
  </>;
}

function InstanceEditor({ instance, onClose, onDone }: { instance?: InstanceStatus; onClose: () => void; onDone: () => Promise<void> }) {
  const [name, setName] = useState(instance?.displayName ?? ''); const [profile, setProfile] = useState(instance?.profile ?? PROFILES[0].value); const [device, setDevice] = useState(instance?.device.name ?? ''); const op = useOperation();
  const editable = !instance || deviceEditable(instance);
  return <Modal title={instance ? '配置实例' : '创建实例'} onClose={onClose}><form onSubmit={e => { e.preventDefault(); void op.run(async () => {
    if (instance) await api.update(instance.id, { displayName: name.trim(), ...(editable && device !== instance.device.name ? { deviceName: device.trim() } : {}) });
    else await api.create(name.trim(), profile, device.trim());
    await onDone();
  }); }}><Field label="实例名称"><input autoFocus required maxLength={128} value={name} onChange={e => setName(e.target.value)} placeholder="例如：开发测试账号" /></Field><Field label="协议版本"><select disabled={!!instance} value={profile} onChange={e => setProfile(e.target.value)}>{PROFILES.map(p => <option key={p.value} value={p.value}>{p.label}</option>)}</select></Field><Field label="设备名称" hint={editable ? '只可在首次登录前、实例离线时修改。留空使用默认名称。' : '设备已绑定或实例正在运行。需要新设备时请创建新实例。'}><input required={!!instance && editable} maxLength={64} value={device} disabled={!editable} onChange={e => setDevice(e.target.value)} placeholder="由服务端生成默认设备" /></Field>
    <p className="muted">{profile.startsWith('macos') ? 'macOS 设备型号固定，设备名称不会改变型号。' : 'Linux 设备名称同时用于设备型号。设备标识由服务端生成。'}</p>
    {instance && <dl className="detail-list"><div><dt>实例 ID</dt><dd><code>{instance.id}</code></dd></div><div><dt>设备型号</dt><dd>{instance.device.model}</dd></div><div><dt>设备 GUID</dt><dd><code>{instance.device.guidHex}</code></dd></div></dl>}
    <Notice kind="error">{op.error}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || !name.trim()}>{op.busy ? '保存中…' : instance ? '保存配置' : '创建实例'}</button></div></form></Modal>;
}

function QrLogin({ instance, onClose, refresh }: { instance: InstanceStatus; onClose: () => void; refresh: () => Promise<void> }) {
  const [url, setUrl] = useState(''); const [error, setError] = useState(''); const [retry, setRetry] = useState(0); const [loading, setLoading] = useState(true);
  useEffect(() => {
    if (instance.online) { setLoading(false); setUrl(''); return; }
    const controller = new AbortController(); let objectUrl = ''; let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const blob = await api.qr(instance.id, controller.signal);
        if (controller.signal.aborted) return;
        if (objectUrl) URL.revokeObjectURL(objectUrl);
        objectUrl = URL.createObjectURL(blob); setUrl(objectUrl); setError('');
      } catch (e) { if (!controller.signal.aborted) setError(errorText(e)); }
      finally { if (!controller.signal.aborted) { setLoading(false); timer = setTimeout(() => void load(), 5000); } }
    }
    setLoading(true); void load();
    return () => { controller.abort(); clearTimeout(timer); if (objectUrl) URL.revokeObjectURL(objectUrl); };
  }, [instance.id, instance.online, retry]);
  return <Modal title={`${instance.displayName} · 扫码登录`} onClose={onClose}><div className="qr-content">{instance.online ? <><div className="qr-success">✓</div><h2>QQ 已登录</h2><p>{instance.nickname} {instance.uin}</p></> : <><p>使用手机 QQ 扫描，并在手机上确认登录。</p><div className="qr-frame">{url ? <img src={url} alt={`${instance.displayName} 的 QQ 登录二维码`} width={256} height={256} /> : <QrCode size={80} aria-hidden="true" />}</div><Badge tone="warn">{stateName(instance.state)}</Badge><p className="muted">{loading ? '正在获取二维码…' : '二维码和登录状态会自动刷新。'}</p></>}</div><Notice kind="error">{error}</Notice><div className="form-actions"><button onClick={() => { setRetry(v => v + 1); void refresh(); }}><RefreshCw size={16} />刷新</button><button className="primary" onClick={onClose}>{instance.online ? '完成' : '关闭'}</button></div></Modal>;
}

function CommandConfirm({ command, instance, onClose, onDone }: { command: 'stop' | 'logout'; instance: InstanceStatus; onClose: () => void; onDone: () => Promise<void> }) {
  const op = useOperation();
  return <Modal title={command === 'stop' ? '停止实例' : '退出 QQ 登录'} onClose={onClose}><p>{command === 'stop' ? `停止 ${instance.displayName} 的连接，保留登录票据以便下次启动。` : `退出 ${instance.displayName}，并清除保存的登录票据。下次启动需要重新扫码。`}</p><Notice kind="error">{op.error}</Notice><div className="form-actions"><button autoFocus onClick={onClose}>取消</button><button className={command === 'logout' ? 'danger' : 'primary'} disabled={op.busy} onClick={() => void op.run(async () => { await api.command(instance.id, command); await onDone(); })}>{op.busy ? '处理中…' : command === 'stop' ? '确认停止' : '退出并清除票据'}</button></div></Modal>;
}

function ExportState({ instance, onClose, onDone }: { instance: InstanceStatus; onClose: () => void; onDone: () => Promise<void> }) {
  const [password, setPassword] = useState(''); const [confirm, setConfirm] = useState(''); const [stop, setStop] = useState(true); const op = useOperation();
  return <Modal title="导出加密登录态" onClose={onClose}><form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (password !== confirm) throw new Error('两次密码不一致。'); const blob = await api.export(instance.id, password, stop); setPassword(''); setConfirm(''); download(blob, `tong-${instance.id}.tongstate`); await onDone(); }); }}><p>将 {instance.displayName} 的设备与登录票据保存到加密文件。</p><Field label="文件加密密码" hint="至少 12 个字符。导入时需要同一密码。"><input autoFocus type="password" required minLength={12} maxLength={1024} autoComplete="new-password" value={password} onChange={e => setPassword(e.target.value)} /></Field><Field label="再次输入密码"><input type="password" required minLength={12} maxLength={1024} autoComplete="new-password" value={confirm} onChange={e => setConfirm(e.target.value)} /></Field><label className="check"><input type="checkbox" checked={stop} onChange={e => setStop(e.target.checked)} />导出前停止源实例</label><Notice kind="warning">{stop ? '目标实例启动前，请确保源实例保持停止。' : '源实例将继续运行。迁移后启动目标前，必须先手动停止源实例。'}</Notice><Notice kind="error">{op.error}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || password.length < 12 || password !== confirm}>{op.busy ? '正在加密…' : '加密并下载'}</button></div></form></Modal>;
}

export function ImportState({ instances, onClose, onDone }: { instances: InstanceStatus[]; onClose: () => void; onDone: () => Promise<void> }) {
  const [file, setFile] = useState<File | null>(null); const [password, setPassword] = useState(''); const [preview, setPreview] = useState<MigrationPreview | null>(null); const [overwrite, setOverwrite] = useState(''); const [ack, setAck] = useState(false); const op = useOperation();
  const targets = instances.filter(i => !i.connected && !i.online && !['starting', 'connecting', 'qr_pending', 'reconnecting'].includes(i.state));
  return <Modal title="导入登录态" onClose={onClose}>{!preview ? <form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (!file) throw new Error('请选择登录态文件。'); const result = await api.preview(file, password); setPreview(result); setPassword(''); }); }}><p>先解密查看迁移信息，再确认导入。</p><Field label="登录态文件"><input autoFocus type="file" accept=".tongstate,application/octet-stream" required onChange={e => setFile(e.target.files?.[0] ?? null)} /></Field><Field label="文件密码"><input type="password" autoComplete="off" required maxLength={1024} value={password} onChange={e => setPassword(e.target.value)} /></Field><Notice kind="error">{op.error}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || !file}>{op.busy ? '正在读取…' : '预览迁移内容'}</button></div></form> : <form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (!ack) throw new Error('请确认迁移条件。'); await api.import(preview.previewId, overwrite); await onDone(); }); }}><dl className="detail-list"><div><dt>账号</dt><dd>{preview.account}</dd></div><div><dt>协议</dt><dd>{preview.profile}</dd></div><div><dt>设备</dt><dd>{preview.deviceName}</dd></div></dl><ul className="conditions">{preview.conditions.map((condition, i) => <li key={i}>{condition}</li>)}</ul><Field label="导入目标" hint="默认新建。发生实例冲突时，可在此显式选择已停止的实例进行覆盖。"><select value={overwrite} onChange={e => { setOverwrite(e.target.value); setAck(false); }}><option value="">新建实例</option>{targets.map(i => <option key={i.id} value={i.id}>覆盖：{i.displayName} ({i.uin || i.id})</option>)}</select></Field>{overwrite && <Notice kind="warning">所选实例的设备和登录票据将被替换。</Notice>}<label className="check"><input type="checkbox" checked={ack} onChange={e => setAck(e.target.checked)} />我已确认源实例停止，并了解上述迁移条件{overwrite ? '及覆盖影响' : ''}。</label><Notice kind="error">{op.error === 'MIGRATION_INSTANCE_CONFLICT' ? '账号或设备已存在。请选择对应的已停止实例进行覆盖，然后重试；当前预览已保留。' : op.error}</Notice><div className="form-actions"><button type="button" disabled={op.busy} onClick={() => { setPreview(null); setAck(false); op.setError(''); }}>重新选文件</button><button className={overwrite ? 'danger' : 'primary'} disabled={op.busy || !ack}>{op.busy ? '正在导入…' : overwrite ? '确认覆盖并导入' : '确认导入'}</button></div></form>}</Modal>;
}
