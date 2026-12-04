import type { ActionDescriptor, ConnectionInput, ConnectionView, InstanceStatus, MigrationPreview, NodeStatus, OneBotResponse, QqLog, Session, SignStatus } from './types';

export const API_ROOT = '/admin/api';
let csrf: string | undefined;
export function setCsrf(value?: string) { csrf = value; }
export class ApiError extends Error {
  constructor(public status: number, message: string, public code?: string) { super(message); }
}
function messageOf(body: unknown, status: number): string {
  if (body && typeof body === 'object') {
    const o = body as Record<string, unknown>;
    for (const key of ['message', 'detail', 'error', 'code', 'title']) if (typeof o[key] === 'string') return o[key] as string;
  }
  return status === 401 ? '管理会话已失效，请重新登录。' : `请求失败（HTTP ${status}）`;
}
export async function request<T>(path: string, options: RequestInit = {}, blob = false): Promise<T> {
  const headers = new Headers(options.headers);
  const method = (options.method ?? 'GET').toUpperCase();
  if (!['GET', 'HEAD'].includes(method)) {
    headers.set('X-Tong-Admin', '1');
    if (csrf) headers.set('X-CSRF-Token', csrf);
  }
  if (typeof options.body === 'string') headers.set('Content-Type', 'application/json');
  const response = await fetch(`${API_ROOT}${path}`, {
    ...options, method, headers, credentials: 'same-origin', cache: 'no-store',
    signal: options.signal ?? AbortSignal.timeout(45_000),
  });
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null);
    if (response.status === 401 && path !== '/auth/login') {
      setCsrf(); window.dispatchEvent(new Event('tong:unauthorized'));
    }
    const message = messageOf(body, response.status);
    const code = body && typeof body === 'object' && 'code' in body && typeof body.code === 'string' ? body.code : message;
    throw new ApiError(response.status, message, code);
  }
  if (blob) return await response.blob() as T;
  if (response.status === 204 || response.headers.get('content-length') === '0') return undefined as T;
  const text = await response.text();
  return (text ? JSON.parse(text) : undefined) as T;
}
const post = <T>(path: string, value?: unknown, blob = false) => request<T>(path, { method: 'POST', body: value === undefined ? undefined : JSON.stringify(value) }, blob);
const instancePath = (id: string) => `/instances/${encodeURIComponent(id)}`;
export const api = {
  session: () => request<Session>('/session'),
  login: (username: string, password: string) => post<{ csrf: string; username: string }>('/auth/login', { username, password }),
  logout: () => post<void>('/auth/logout'),
  instances: () => request<InstanceStatus[]>('/instances'),
  create: (displayName: string, profile: string, deviceName?: string) => post<InstanceStatus>('/instances', { displayName, profile, deviceName: deviceName || undefined }),
  update: (id: string, value: { displayName: string; deviceName?: string }) => request<InstanceStatus>(instancePath(id), { method: 'PATCH', body: JSON.stringify(value) }),
  command: (id: string, command: 'start' | 'stop' | 'logout') => post<void>(`${instancePath(id)}/${command}`),
  qr: (id: string, signal?: AbortSignal) => request<Blob>(`${instancePath(id)}/qr`, { signal }, true),
  catalog: () => request<ActionDescriptor[]>('/catalog'),
  call: (instanceId: string, action: string, params: Record<string, unknown>) => post<OneBotResponse>('/debug/call', { instanceId, action, params }),
  upload: (file: File) => { const body = new FormData(); body.append('file', file); return request<{ file: string; size: number; mediaType: string }>('/debug/upload', { method: 'POST', body }); },
  logs: () => request<QqLog[]>('/logs'),
  nodes: () => request<NodeStatus[]>('/nodes'),
  connections: () => request<ConnectionView[]>('/onebot/connections'),
  createConnection: (value: ConnectionInput) => post<ConnectionView>('/onebot/connections', value),
  updateConnection: (id: string, value: ConnectionInput & { revision: number }) => request<ConnectionView>(`/onebot/connections/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(value) }),
  deleteConnection: (id: string, revision: number) => request<void>(`/onebot/connections/${encodeURIComponent(id)}`, { method: 'DELETE', body: JSON.stringify({ revision }) }),
  signStatus: () => request<SignStatus>('/sign/status'),
  export: (id: string, password: string, stopSource: boolean) => post<Blob>(`${instancePath(id)}/export`, { password, stopSource }, true),
  preview: (file: File, password: string) => {
    const body = new FormData(); body.append('file', file); body.append('password', password);
    return request<MigrationPreview>('/migration/preview', { method: 'POST', body });
  },
  import: (previewId: string, overwriteId?: string) => post<InstanceStatus>('/migration/import', { previewId, overwriteId: overwriteId || undefined }),
};
const statusErrors: Record<string, string> = {
  onebot_revision_conflict: '配置版本已变更，请读取最新版本后重试',
  onebot_name_conflict: '同一账号已有此名称，请更换连接名称',
  onebot_port_conflict: '端口已被其他已启用连接占用，请更换端口或停用该连接',
  onebot_connection_limit: '最多保存 32 个连接，请删除不需要的连接后重试',
  onebot_connection_not_found: '连接已不存在，请刷新列表',
  onebot_kind_immutable: '连接类型不可修改，请新建另一类型的连接',
  onebot_name_invalid: '连接名称需为 1–64 个字符且不含控制字符',
  onebot_kind_invalid: '不支持此连接类型', onebot_revision_invalid: '配置版本无效，请刷新后重试',
  onebot_interval_invalid: '心跳需为 5–3600 秒，重连 1–300 秒，超时 1–120 秒',
  onebot_token_invalid: '令牌需为 16–4096 个可见 ASCII 字符且不含空格',
  onebot_token_required: '此连接必须设置访问令牌', onebot_secret_invalid: '密钥格式无效，最多 4096 字符且不含控制字符',
  onebot_listener_invalid: '监听地址需为 IPv4 或 IPv6，端口为 1024–65535',
  onebot_url_invalid: '目标地址无效，不能包含用户名、密码、查询参数或片段',
  onebot_unused_field: '当前连接类型不支持此配置字段',
  onebot_config_too_large: '连接配置超过服务端存储限制', onebot_config_link_rejected: '连接配置存储路径校验失败',
  onebot_bind_failed: '监听启动失败，请检查端口占用和监听地址',
  onebot_manager_stopped: '连接管理服务已停止',
  sign_not_configured: '签名服务配置缺失', sign_service_unavailable: '签名服务暂不可用',
  sign_capability_rejected: '签名服务能力校验失败', sign_profile_unavailable: '签名服务不支持当前协议',
  sign_security_source_unavailable: '签名服务安全认证不可用', sign_mac_policy_mismatch: 'macOS 签名策略不匹配',
  sign_lease_interval_missing: '签名服务未返回租约间隔', sign_lease_interval_invalid: '签名服务租约间隔无效',
  sign_lease_rejected: '签名服务拒绝租约请求', sign_response_invalid: '签名服务响应格式无效',
  sign_lease_close_unconfirmed: '签名服务租约关闭结果未确认',
  qq_login_rejected: 'QQ 拒绝登录', qq_registration_failed: 'QQ 上线注册失败',
  qq_kicked: 'QQ 账号被强制下线', qq_transport_failed: 'QQ 连接通信失败', qq_logout_unconfirmed: 'QQ 退出结果未确认',
  reconnect_limit_reached: '重连次数已达上限', operation_timeout: '操作超时',
  protocol_operation_unsupported: '当前协议不支持此操作', protocol_operation_failed: '协议操作失败',
  runtime_not_started: '实例尚未启动', already_online: '账号已在线',
  qr_unavailable: '二维码不可用', qr_not_ready: '二维码尚未就绪', qr_codeexpired: '二维码已过期',
  qr_canceled: '已取消扫码登录', qr_invalid: '二维码已失效',
  device_utf8_limit: '设备名称或型号超过 UTF-8 字节限制',
};
function statusErrorLabel(code: string) {
  const key = code.toLowerCase();
  return statusErrors[key] ?? (/^qq_login_rejected_-?\d+$/.test(key) ? 'QQ 拒绝登录' :
    /^(tong_|macos_)/.test(key) ? '签名服务运行异常' : undefined);
}
export function statusError(code: string) { return `${statusErrorLabel(code) ?? '运行状态异常'}（${code}）`; }
export function errorText(error: unknown) {
  if (!(error instanceof Error)) return '操作失败，请重试。';
  if (error instanceof ApiError && error.code && statusErrorLabel(error.code)) return statusError(error.code);
  return statusErrorLabel(error.message) ? statusError(error.message) : error.message;
}
export function download(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement('a'); link.href = url; link.download = name;
  document.body.append(link); link.click(); link.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
export function exportJsonLines(items: unknown[], name: string) {
  download(new Blob([items.map(item => JSON.stringify(item)).join('\n')], { type: 'application/x-ndjson;charset=utf-8' }), name);
}
