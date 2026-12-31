import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { ChevronLeft, ChevronRight, Download, KeyRound, Trash2, Pencil, Play, Plus, QrCode, RefreshCw, RotateCcw, Search, Square, Upload } from 'lucide-react';
import { AccountBatch } from './AccountBatch';
import { inQrPhase, needsQrLogin, requiresQrLogin, signMissing } from './accountActions';
export { signMissing } from './accountActions';
import { PasswordLogin, waitingForVerification } from './PasswordLogin';
import { api, ApiError, download, errorText, statusError } from './api';
import { SigningFields } from './SigningFields';
import { pageLink } from './navigation';
import { Badge, Empty, Field, Modal, Notice, useOperation } from './ui';
import { PROFILES, type InstanceStatus, type MigrationPreview, type NodeStatus, type SignStatus } from './types';

import { stateName } from './display';
export { stateName } from './display';
export function deviceEditable(instance: InstanceStatus) {
  return !instance.device.bound && !instance.online && !instance.connected && ['offline', 'stopped', 'logged_out', 'error'].includes(instance.state);
}
const pageSize = 20;
const filters = { all: '全部', online: '在线', offline: '未在线', pending: '待验证', error: '异常' };
type AccountFilter = keyof typeof filters;

function loginLabel(instance: InstanceStatus) {
  if (needsQrLogin(instance)) return '重新扫码登录';
  if (!instance.connected || instance.online) return '启动 / 登录';
  return instance.hasTickets ? '重新登录' : '重新扫码登录';
}
export function Accounts({ instances, nodes, refresh, loading, unavailable = false, initialAccount = '', sign }: { instances: InstanceStatus[]; nodes: NodeStatus[]; refresh: () => Promise<void>; loading: boolean; unavailable?: boolean; initialAccount?: string; sign?: SignStatus | null }) {
  const [search, setSearch] = useState(initialAccount);
  const [only, setOnly] = useState<AccountFilter>('all');
  const [page, setPage] = useState(1);
  const [checked, setChecked] = useState(new Set<string>());
  const toolbar = useRef<HTMLDivElement>(null);
  const [modal, setModal] = useState<{ mode: 'create' | 'edit' | 'qr' | 'password' | 'verify' | 'export' | 'import' | 'stop' | 'delete'; id?: string; renew?: boolean } | null>(null);
  const [starting, setStarting] = useState<string | null>(null); const [startError, setStartError] = useState('');
  const [success, setSuccess] = useState(''); const op = useOperation();
  const selected = instances.find(item => item.id === modal?.id);
  const groups = useMemo(() => {
    const query = search.trim().toLowerCase();
    const all = instances.filter(item => `${item.displayName} ${item.nickname} ${item.uin || ''} ${item.id} ${item.device.name}`.toLowerCase().includes(query));
    return {
      all, online: all.filter(item => item.online), offline: all.filter(item => !item.online),
      pending: all.filter(item => !item.online && !item.transferSuspended && (inQrPhase(item) || waitingForVerification(item.state) || needsQrLogin(item))),
      error: all.filter(item => item.error || item.state === 'error' || item.packetDebugStatus?.error || signMissing(item)),
    };
  }, [instances, search]);
  const filtered = groups[only];
  const pageCount = Math.max(1, Math.ceil(filtered.length / pageSize));
  const current = Math.min(page, pageCount);
  const rows = filtered.slice((current - 1) * pageSize, current * pageSize);
  const chosen = useMemo(() => unavailable ? [] : filtered.filter(item => checked.has(item.id)), [checked, filtered, unavailable]);
  const pageSelected = rows.filter(item => checked.has(item.id)).length;
  useEffect(() => {
    if (page !== current) setPage(current);
    if (checked.size !== chosen.length) setChecked(new Set(chosen.map(item => item.id)));
  }, [page, current, checked, chosen]);
  function filter(query: string, status: AccountFilter) {
    setSearch(query); setOnly(status); setPage(1); setChecked(new Set());
  }
  function select(items: InstanceStatus[], value: boolean) {
    setChecked(previous => {
      const next = new Set(previous);
      for (const item of items) {
        if (value) next.add(item.id); else next.delete(item.id);
      }
      return next;
    });
  }
  function goToPage(next: number) {
    setPage(next);
    toolbar.current?.scrollIntoView({ block: 'start' });
  }
  const start = (id: string, renew = false) => void op.run(async () => {
    setStarting(id); setStartError(''); setModal({ mode: 'qr', id, renew });
    try { await api.command(id, renew ? 'renew-qr' : 'start'); setStarting(null); await refresh(); }
    catch (cause) {
      setStartError(errorText(cause));
      if (requiresQrLogin(cause instanceof ApiError ? cause.code : cause instanceof Error ? cause.message : null)) {
        setModal(current => current?.mode === 'qr' && current.id === id ? { ...current, renew: true } : current);
      }
      throw cause;
    }
    finally { setStarting(null); }
  });
  const done = async (message: string) => { setModal(null); setSuccess(message); await refresh(); };
  return <>
    <div className="page-heading">
      <div><h1 id="page-title" tabIndex={-1}>账号与实例</h1><p>在线 {unavailable ? '— / —' : `${instances.filter(i => i.online).length} / ${instances.length}`} · 管理登录与设备</p></div>
      <div className="actions">
        <button disabled={op.busy} onClick={() => setModal({ mode: 'import' })}><Upload size={17} />导入登录态</button>
        <button disabled={op.busy} className="primary" onClick={() => setModal({ mode: 'create' })}><Plus size={18} />创建实例</button>
      </div>
    </div>
    <Notice kind="success">{success}</Notice><Notice kind="error">{op.error}</Notice>
    <div className="account-toolbar" ref={toolbar}>
      <div className="account-filters" role="group" aria-label="账号状态">
        {(Object.keys(filters) as AccountFilter[]).map(key => <button key={key} disabled={op.busy} aria-pressed={only === key}
          onClick={() => { if (key !== only) filter(search, key); }}>
          {filters[key]}<span>{unavailable ? '—' : groups[key].length}</span>
        </button>)}
      </div>
      <label className="account-search"><Search size={16} /><input aria-label="查找账号" type="search" value={search} disabled={op.busy}
        placeholder="名称、QQ 号、设备或实例 ID" onChange={e => filter(e.target.value, only)} /></label>
      <button disabled={loading || op.busy} onClick={() => void refresh()}><RefreshCw size={16} />刷新</button>
    </div>
    <AccountBatch instances={instances} selected={chosen} nodes={nodes} op={op} refresh={refresh} onFinish={retry => { setChecked(retry); setSuccess(''); }}>
      {!unavailable && rows.length > 0 && <>
        <label className="check"><input type="checkbox" disabled={op.busy} checked={pageSelected === rows.length}
          ref={el => { if (el) el.indeterminate = pageSelected > 0 && pageSelected < rows.length; }}
          onChange={e => select(rows, e.target.checked)} />{pageCount > 1 ? '全选本页' : '全选当前结果'}</label>
        <strong aria-live="polite">已选 {chosen.length} 个</strong>
        {pageCount > 1 && chosen.length < filtered.length && <button className="small" disabled={op.busy} onClick={() => select(filtered, true)}>全选 {filtered.length} 个结果</button>}
        {chosen.length > 0 && <button className="small" disabled={op.busy} onClick={() => setChecked(new Set())}>清空选择</button>}
      </>}
    </AccountBatch>
    {loading && !instances.length ? <div className="loading">正在载入账号…</div> : unavailable ? <Empty title="账号数据暂不可用">请重试读取账号，恢复后会自动显示最新状态。</Empty> : !filtered.length ? <Empty title={instances.length ? '没有符合条件的账号' : '创建你的第一个实例'}>{instances.length ? <button className="small" disabled={op.busy} onClick={() => filter('', 'all')}>清除筛选</button> : '选择 QQ 协议和设备名称，创建后可用手机 QQ 扫码或账号密码登录。'}</Empty> :
      <div className="table-container" role="region" aria-label="账号与实例列表" tabIndex={0}><table className="account-table"><caption className="sr-only">账号连接与认证状态</caption><thead><tr>{['账号', 'QQ 连接', '签名 / 认证', 'OneBot', '协议 / 设备', '操作'].map(label => <th scope="col" key={label}>{label}</th>)}</tr></thead><tbody>{rows.map(item => <tr key={item.id} data-selected={checked.has(item.id)}>
        <th scope="row">
          <label className="account-cell">
            <input type="checkbox" aria-label={`选择 ${item.displayName}`} checked={checked.has(item.id)} disabled={op.busy} onChange={e => select([item], e.target.checked)} />
            <span className="account-avatar" aria-hidden="true">{(item.nickname || item.displayName).slice(0, 1)}</span>
            <span><strong>{item.displayName}</strong><small>{item.uin ? `${item.nickname || 'QQ'} · ${item.uin}` : '尚未绑定 QQ'}</small></span>
          </label>
          {item.error && <p className="row-error">{statusError(item.error, item.signingRejection)}</p>}
          {item.signingRejection && item.signingRejection.code === item.error && <details>
            <summary>签名诊断</summary>
            <dl className="log-details"><SigningFields data={item.signingRejection} /></dl>
            <a href={pageLink('logs', item.id)}>查看此账号的日志</a>
          </details>}
        </th>
        <td data-label="QQ 连接"><Badge tone={item.transferSuspended ? 'warn' : item.online ? 'good' : item.error ? 'bad' : 'neutral'}>{item.transferSuspended ? '迁移已导出' : stateName(item.state)}</Badge><small>{item.transferSuspended ? '本机登录已暂停' : item.online ? '已登录' : item.connected ? '已连接 · 未登录' : '未连接'}</small>{item.packetDebug && <small><Badge tone={item.packetDebugStatus?.error ? 'bad' : 'warn'}>{item.packetDebugStatus?.error ? 'Debug 记录异常' : item.packetDebugStatus?.recording ? 'Debug 记录中' : 'Debug 已启用'}</Badge></small>}</td>
        <td data-label="签名 / 认证"><Badge tone={item.signHealthy ? 'good' : signMissing(item, nodes) ? 'warn' : 'neutral'}>{signMissing(item, nodes) ? '配置缺失' : item.signState === 'checking' ? '检测中' : item.signHealthy ? '健康' : '未就绪'}</Badge><small>{item.tokenReady ? '认证就绪' : '认证未就绪'} · {item.hasTickets ? '有票据' : '无票据'}</small></td>
        <td data-label="OneBot"><a href={`#nodes?${new URLSearchParams({ account: item.id })}`}><Badge tone={item.oneBotAvailable ? 'good' : 'neutral'}>{item.oneBotState || '未报告'}</Badge></a></td>
        <td data-label="协议 / 设备"><span>{item.profile.startsWith('macos-') ? 'Mac QQ' : 'Linux QQ'}</span><details className="device-details"><summary>{item.device.name}</summary><dl><dt>协议版本</dt><dd>{item.profile}</dd><dt>设备状态</dt><dd>{item.device.bound ? '已绑定' : '未绑定'}</dd><dt>实例 ID</dt><dd>{item.id}</dd></dl></details></td>
        <td data-label="操作"><div className="account-actions">{item.transferSuspended ? <button className="small" disabled={op.busy} onClick={() => void op.run(async () => { await api.resume(item.id); await refresh(); setSuccess('本机实例已恢复；启动前请确保迁移目标已停止。'); })}><RotateCcw size={15} />恢复本机</button> : <>
          <button className="primary small" disabled={op.busy || signMissing(item, nodes) || item.online} onClick={() => start(item.id, needsQrLogin(item))}>
            <Play size={15} />{starting === item.id ? '正在启动…' : loginLabel(item)}
          </button>
          {!item.online && item.connected && waitingForVerification(item.state) &&
            <button className="small" disabled={op.busy} onClick={() => setModal({ mode: 'verify', id: item.id })}><KeyRound size={15} />继续验证</button>}
          {!item.online &&
            <button className="small" disabled={op.busy || signMissing(item, nodes)} onClick={() => setModal({ mode: 'password', id: item.id })}>
              <KeyRound size={15} />密码登录
            </button>}
          {item.hasTickets && !needsQrLogin(item) && !item.online && <button className="small" disabled={op.busy || signMissing(item, nodes)} onClick={() => start(item.id, true)}><QrCode size={16} />重新扫码登录</button>}
          {signMissing(item, nodes) && <a className="small" href="#settings">配置签名后启动</a>}
          <button className="small" disabled={op.busy} onClick={() => { setStartError(''); setModal({ mode: 'qr', id: item.id, renew: needsQrLogin(item) }); }}><QrCode size={16} />二维码</button>
          <button className="small" disabled={op.busy} onClick={() => setModal({ mode: 'edit', id: item.id })}><Pencil size={15} />配置</button>
          <button className="small" disabled={op.busy} onClick={() => setModal({ mode: 'export', id: item.id })}><Download size={15} />导出</button>
          <button className="small" disabled={op.busy || ['offline', 'stopped'].includes(item.state)} onClick={() => setModal({ mode: 'stop', id: item.id })}><Square size={14} />停止</button>
        </>}
          <button className="small danger-text" disabled={op.busy} onClick={() => setModal({ mode: 'delete', id: item.id })}><Trash2 size={15} />删除</button>
        </div></td>
      </tr>)}</tbody></table></div>}
    {!unavailable && pageCount > 1 && <nav aria-label="账号分页" className="account-pages">
      <span className="count">{(current - 1) * pageSize + 1}–{(current - 1) * pageSize + rows.length} / {filtered.length}</span>
      <button className="icon-button" aria-label="上一页" disabled={current === 1 || op.busy} onClick={() => goToPage(current - 1)}><ChevronLeft size={16} /></button>
      <select aria-label="跳转页码" value={current} disabled={op.busy} onChange={e => goToPage(Number(e.target.value))}>
        {Array.from({ length: pageCount }, (_, i) => <option key={i} value={i + 1}>第 {i + 1} / {pageCount} 页</option>)}
      </select>
      <button className="icon-button" aria-label="下一页" disabled={current === pageCount || op.busy} onClick={() => goToPage(current + 1)}><ChevronRight size={16} /></button>
    </nav>}
    {modal?.mode === 'create' && <InstanceEditor sign={sign} onClose={() => setModal(null)} onDone={() => done('实例已创建，可以启动登录。')} />}
    {modal?.mode === 'edit' && selected && <InstanceEditor sign={sign} instance={selected} onClose={() => setModal(null)} onDone={() => done('实例配置已保存。')} />}
    {selected && (modal?.mode === 'password' || modal?.mode === 'verify' || modal?.mode === 'qr') && (
      modal.mode !== 'qr' && !selected.online
        ? <PasswordLogin key={selected.id} instance={selected} newLogin={modal.mode === 'password'} onClose={() => setModal(null)} refresh={refresh}
            onQr={() => start(selected.id, selected.hasTickets)} />
        : <QrLogin instance={selected} starting={starting === selected.id} startError={modal.mode === 'qr' ? startError : ''} renew={!!modal.renew || needsQrLogin(selected)} onStart={() => start(selected.id, !!modal.renew || needsQrLogin(selected))} onClose={() => setModal(null)} refresh={refresh} />
    )}
    {modal?.mode === 'export' && selected && <ExportState instance={selected} onClose={() => setModal(null)} onDone={() => done('加密登录态已下载。')} />}
    {modal?.mode === 'import' && <ImportState onClose={() => setModal(null)} onDone={() => done('登录态已导入。目标实例不会自动启动；请保持源实例停止。')} />}
    {(modal?.mode === 'stop' || modal?.mode === 'delete') && selected && <CommandConfirm command={modal.mode} instance={selected} onClose={() => setModal(null)} onDone={() => done(modal.mode === 'stop' ? '实例已停止。' : '实例及本机数据、关联 OneBot 连接已删除。')} />}
  </>;
}

function InstanceEditor({ instance, sign, onClose, onDone }: { instance?: InstanceStatus; sign?: SignStatus | null; onClose: () => void; onDone: () => Promise<void> }) {
  const [name, setName] = useState(instance?.displayName ?? ''); const [profile, setProfile] = useState(instance?.profile ?? PROFILES[0].value); const [device, setDevice] = useState(instance?.device.name ?? ''); const op = useOperation();
  const [packetDebug, setPacketDebug] = useState(instance?.packetDebug ?? false); const debugId = useId();
  const [rosterCache, setRosterCache] = useState(instance?.rosterCache ?? true); const rosterId = useId();
  const editable = !instance || deviceEditable(instance);
  const available = (value: string) => !!sign?.configured && !!sign.profiles.find(p => p.profile === value)?.available;
  const profileReady = available(profile);
  const unavailableProfiles = PROFILES.filter(p => !available(p.value));
  return <Modal title={instance ? '配置实例' : '创建实例'} onClose={onClose}><form onSubmit={e => { e.preventDefault(); void op.run(async () => {
    if (instance) await api.update(instance.id, { displayName: name.trim(), packetDebug, rosterCache, ...(editable && device !== instance.device.name ? { deviceName: device.trim() } : {}) });
    else { if (!profileReady) throw new Error('SIGN_PROFILE_UNAVAILABLE'); await api.create(name.trim(), profile, device.trim()); }
    await onDone();
  }); }}><Field label="实例名称"><input autoFocus required maxLength={128} value={name} onChange={e => setName(e.target.value)} placeholder="例如：开发测试账号" /></Field><Field label="协议版本" hint="选择模拟的 QQ 客户端协议，与 Bot 所在电脑的操作系统无关。实例创建后协议固定；更换协议请创建独立实例。"><select name="profile" disabled={!!instance} value={profile} onChange={e => setProfile(e.target.value)}>{PROFILES.map(p => <option disabled={!instance && !available(p.value)} key={p.value} value={p.value}>{p.label}{!instance && !available(p.value) ? ' · 不可用' : ''}</option>)}</select></Field>
    {!instance && unavailableProfiles.length > 0 && <Notice kind="warning">{unavailableProfiles.map(p => p.label).join('、')} 暂不可用。{!sign?.configured ? '请先配置 Tong.sign 地址和密钥。' : sign.state === 'checking' ? '正在查询签名服务能力。' : '签名服务未报告所需的完整能力；Mac SDK 要求 Tong.sign 运行于 Linux x64。'}<a href="#settings">查看签名设置</a></Notice>}<Field label="设备名称" hint={editable ? '仅支持 1–64 位 ASCII 字母、数字、下划线和短横线；只可在首次登录前、实例离线时修改。留空使用默认名称。' : '设备已绑定或实例正在运行。需要新设备时请创建新实例。'}><input required={!!instance && editable} maxLength={64} pattern="[A-Za-z0-9_-]{1,64}" value={device} disabled={!editable} onChange={e => setDevice(e.target.value)} placeholder="由服务端生成默认设备" /></Field>
    <p className="muted">{profile.startsWith('macos-') ? 'Mac 设备 GUID 由 Tong.sign SDK 生成并绑定，首次登录前保存。' : 'Linux 设备名称同时用于设备型号。设备标识由服务端生成。'}</p>
    {instance && <section className="packet-debug-settings" aria-label="账号数据包记录"><label className="check" htmlFor={debugId}><input id={debugId} name="packetDebug" type="checkbox" checked={packetDebug} disabled={op.busy} aria-describedby={`${debugId}-hint`} onChange={e => setPacketDebug(e.target.checked)} />Debug：记录此账号完整收发包</label><p className="muted" id={`${debugId}-hint`}>保存后立即生效，无需重启账号。记录 QQ 主连接的登录、心跳、请求和推送；其他账号保持各自设置。原始包包含消息和认证数据，按账号保存在服务器私有目录，不自动清理。</p>{instance.packetDebugStatus?.directory && <p className="muted">记录目录：<code>{instance.packetDebugStatus.directory}</code></p>}{instance.packetDebugStatus?.error && <Notice kind="error">{statusError(instance.packetDebugStatus.error)}；账号连接不受影响。</Notice>}</section>}
    {instance && <section className="packet-debug-settings" aria-label="群消息发送者缓存"><label className="check" htmlFor={rosterId}><input id={rosterId} name="rosterCache" type="checkbox" checked={rosterCache} disabled={op.busy} aria-describedby={`${rosterId}-hint`} onChange={e => setRosterCache(e.target.checked)} />群消息 sender 优先使用缓存</label><p className="muted" id={`${rosterId}-hint`}>开启后优先使用有效的群成员名单；首次消息、缓存过期或权限变更时自动读取真实名单，补全 sender.role 后再推送。关闭后每次补全都请求新名单。读取最多等待 20 秒，不阻塞 QQ 心跳和消息确认；失败时保留消息、不猜测角色，并记录警告。保存后立即生效，无需重启账号。</p></section>}
    {instance && <dl className="detail-list"><div><dt>实例 ID</dt><dd><code>{instance.id}</code></dd></div><div><dt>设备型号</dt><dd>{instance.device.model}</dd></div><div><dt>设备 GUID</dt><dd><code>{instance.device.guidHex}</code></dd></div></dl>}
    <Notice kind="error">{op.error}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || (!instance && !profileReady)}>{op.busy ? '保存中…' : instance ? '保存配置' : '创建实例'}</button></div></form></Modal>;
}

function QrLogin({ instance, onClose, refresh, onStart, starting = false, startError = '', renew = false }: { instance: InstanceStatus; onClose: () => void; refresh: () => Promise<void>; onStart: () => void; starting?: boolean; startError?: string; renew?: boolean }) {
  const [url, setUrl] = useState(''); const [error, setError] = useState(''); const [retry, setRetry] = useState(0); const [loading, setLoading] = useState(true);
  const qrPhase = inQrPhase(instance);
  const qrReady = ['waiting-for-scan', 'waiting-for-confirmation'].includes(instance.state);
  useEffect(() => {
    setUrl(''); setError('');
    if (starting || startError || instance.online || instance.error || !qrPhase) { setLoading(starting); return; }
    const controller = new AbortController(); let objectUrl = ''; let timer: ReturnType<typeof setTimeout>;
    async function load() {
      let poll = true;
      try {
        const blob = await api.qr(instance.id, controller.signal);
        if (controller.signal.aborted) return;
        if (objectUrl) URL.revokeObjectURL(objectUrl);
        objectUrl = blob ? URL.createObjectURL(blob) : ''; setUrl(objectUrl); setError('');
      } catch (e) {
        if (!controller.signal.aborted) {
          setError(errorText(e)); setUrl('');
          if (e instanceof ApiError && [401, 404, 409].includes(e.status)) poll = false;
        }
      }
      finally { if (!controller.signal.aborted) { setLoading(false); if (poll) timer = setTimeout(() => void load(), 2000); } }
    }
    setLoading(true); void load();
    return () => { controller.abort(); clearTimeout(timer); if (objectUrl) URL.revokeObjectURL(objectUrl); };
  }, [instance.id, instance.online, instance.error, qrPhase, qrReady, starting, startError, retry]);
  const failure = startError || (instance.error ? statusError(instance.error, instance.signingRejection) : error);
  const canStart = !instance.online && (qrPhase || !instance.connected || !!startError);
  const instructions = qrPhase ? instance.hasTickets ? '使用原 QQ 账号扫描，并在手机上确认登录。' : '使用手机 QQ 扫描，并在手机上确认登录。' : instance.state === 'authenticating' ? '扫码已确认，正在完成登录认证，无需再次扫码。' : instance.pendingLogin && renew ? '上次登录未完成。将在此实例重新扫码，保留设备与 OneBot 配置，无需创建新实例。' : renew ? '重新扫码后更新登录态，账号、设备和 OneBot 连接配置会保留。请使用原 QQ 账号扫码确认。' : instance.hasTickets ? '将使用已保存的登录态恢复登录，无需重新获取二维码。' : '启动后将自动更新登录状态。';
  return <Modal title={`${instance.displayName} · ${qrPhase || renew ? '扫码登录' : '登录状态'}`} onClose={onClose}><div className="qr-content">{instance.online ? <><div className="qr-success">✓</div><h2>QQ 已登录</h2><p>{instance.nickname} {instance.uin}</p></> : <><p>{instructions}</p>{qrPhase && <div className="qr-frame">{url && !failure ? <img src={url} alt={`${instance.displayName} 的 QQ 登录二维码`} width={256} height={256} /> : <QrCode size={80} aria-hidden="true" />}</div>}<Badge tone="warn">{starting ? '正在启动账号' : failure ? '登录暂不可用' : stateName(instance.state)}</Badge><p className="muted">{starting ? '正在连接服务，请稍候。' : failure ? renew ? '请处理下方提示后重新扫码登录。' : '请检查下方原因及签名服务配置后重试登录。' : !qrPhase ? '登录状态会自动更新。' : loading ? '正在获取二维码…' : url ? '等待扫码，二维码和登录状态会自动刷新。' : '正在等待二维码，生成后会自动显示。'}</p></>}</div><Notice kind="error">{!starting && !instance.online ? failure : ''}</Notice><div className="form-actions"><button disabled={starting} onClick={() => { if (canStart) onStart(); else { setRetry(v => v + 1); void refresh(); } }}><RefreshCw size={16} />{canStart ? renew ? '重新扫码登录' : instance.hasTickets ? '重新登录' : '重新获取二维码' : '刷新'}</button><button className="primary" onClick={onClose}>{instance.online ? '完成' : '关闭'}</button></div></Modal>;
}

function CommandConfirm({ command, instance, onClose, onDone }: { command: 'stop' | 'delete'; instance: InstanceStatus; onClose: () => void; onDone: () => Promise<void> }) {
  const op = useOperation();
  // React focuses before showModal() but omits the HTML attribute. Set the native
  // property too, so the dialog's own focus algorithm chooses the safe action.
  return <Modal title={command === 'stop' ? '停止实例' : '删除实例'} onClose={onClose}>
    <p>{command === 'stop' ? `停止 ${instance.displayName} 的连接，保留登录票据以便下次启动。` : `删除 ${instance.displayName}：停止连接，并永久删除此实例的本机设备、登录票据和关联 OneBot 连接。此操作无法撤销；再次使用需创建实例并重新扫码。`}</p>
    <Notice kind="error">{op.error}</Notice>
    <div className="form-actions">
      <button autoFocus ref={button => { if (button) button.autofocus = true; }} onClick={onClose}>取消</button>
      <button className={command === 'delete' ? 'danger' : 'primary'} disabled={op.busy} onClick={() => void op.run(async () => {
        if (command === 'delete') await api.deleteInstance(instance.id);
        else await api.command(instance.id, 'stop');
        await onDone();
      })}>{op.busy ? '处理中…' : command === 'stop' ? '确认停止' : '确认删除'}</button>
    </div>
  </Modal>;
}

function ExportState({ instance, onClose, onDone }: { instance: InstanceStatus; onClose: () => void; onDone: () => Promise<void> }) {
  const [password, setPassword] = useState(''); const [confirm, setConfirm] = useState(''); const op = useOperation();
  return <Modal title="导出加密登录态" onClose={onClose}><form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (password !== confirm) throw new Error('两次密码不一致。'); const blob = await api.export(instance.id, password); setPassword(''); setConfirm(''); download(blob, `tong-${instance.id.slice(0, 8)}.tongaccount`); await onDone(); }); }}><p>将 {instance.displayName} 的设备与登录票据保存到 Tong 加密迁移文件。导出会停止并暂停本机实例。</p><Field label="文件加密密码" hint="至少 8 个字符。导入时需要同一密码。"><input autoFocus type="password" required minLength={8} maxLength={256} autoComplete="new-password" value={password} onChange={e => setPassword(e.target.value)} /></Field><Field label="再次输入密码"><input type="password" required minLength={8} maxLength={256} autoComplete="new-password" value={confirm} onChange={e => setConfirm(e.target.value)} /></Field><Notice kind="warning">导出后本机账号会保持暂停。若要在本机恢复使用，请点击实例上的“恢复本机”；同一账号不能同时在两台设备运行。</Notice><Notice kind="error">{op.error}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || password.length < 8 || password !== confirm}>{op.busy ? '正在加密…' : '停止、加密并下载'}</button></div></form></Modal>;
}

export function ImportState({ onClose, onDone }: { onClose: () => void; onDone: () => Promise<void> }) {
  const [file, setFile] = useState<File | null>(null); const [password, setPassword] = useState(''); const [preview, setPreview] = useState<MigrationPreview | null>(null); const [ack, setAck] = useState(false); const op = useOperation();
  const importError = (error: string) => ({
    TRANSFER_AUTHENTICATION_FAILED: '文件密码错误或文件已损坏，请检查密码和文件。',
    TRANSFER_FORMAT_INVALID: '文件格式无效或文件已损坏。',
    TRANSFER_VERSION_UNSUPPORTED: '此迁移文件版本暂不支持。',
    ACCOUNT_ALREADY_EXISTS: '此 QQ 账号已存在，不能重复导入。',
    ACCOUNT_DEVICE_ALREADY_EXISTS: '此设备身份已存在，不能重复导入。',
    ACCOUNT_LIMIT: '账号数量已达上限，请先移除不需要的实例。',
  }[error] ?? error);
  return <Modal title="导入登录态" onClose={onClose}>{!preview ? <form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (!file) throw new Error('请选择登录态文件。'); const result = await api.preview(file, password); setPreview(result); setPassword(''); }); }}><p>选择 Tong 导出的 .tongaccount 文件，先解密查看迁移信息，再确认导入。</p><Field label="登录态文件"><input autoFocus type="file" accept=".tongaccount,application/json" required onChange={e => setFile(e.target.files?.[0] ?? null)} /></Field><Field label="文件密码"><input type="password" autoComplete="off" required minLength={8} maxLength={256} value={password} onChange={e => setPassword(e.target.value)} /></Field><Notice kind="error">{importError(op.error)}</Notice><div className="form-actions"><button type="button" onClick={onClose}>取消</button><button className="primary" disabled={op.busy || !file}>{op.busy ? '正在读取…' : '预览迁移内容'}</button></div></form> : <form onSubmit={e => { e.preventDefault(); void op.run(async () => { if (!ack) throw new Error('请确认迁移条件。'); await api.import(preview.previewId); await onDone(); }); }}><dl className="detail-list"><div><dt>账号</dt><dd>{preview.account}</dd></div><div><dt>协议</dt><dd>{preview.profile}</dd></div><div><dt>设备</dt><dd>{preview.deviceName}</dd></div></dl><ul className="conditions">{preview.conditions.map((condition, i) => <li key={i}>{condition}</li>)}</ul><Notice kind="warning">导入会新建实例且不会自动启动。若此机刚导出该账号，源实例需保持暂停；如需本机恢复，请先在源实例上明确恢复，并确保目标已停止。</Notice><label className="check"><input type="checkbox" checked={ack} onChange={e => setAck(e.target.checked)} />我已确认迁移条件，并确保源账号不会与导入账号同时运行。</label><Notice kind="error">{importError(op.error)}</Notice><div className="form-actions"><button type="button" disabled={op.busy} onClick={() => { setPreview(null); setAck(false); op.setError(''); }}>重新选文件</button><button className="primary" disabled={op.busy || !ack}>{op.busy ? '正在导入…' : '确认导入'}</button></div></form>}</Modal>;
}
