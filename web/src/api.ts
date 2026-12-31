import type { ActionDescriptor, ConnectionInput, ConnectionView, DefaultConnections, DefaultConnectionsInput, InstanceStatus, MigrationPreview, NodeStatus, OneBotCatalogAction, OneBotResponse, QqLog, Session, SignQuota, SignStatus } from './types';
export type { SignQuota } from './types';

export const API_ROOT = '/admin/api';
export interface SignSettings { url: string; hasToken: boolean; configured: boolean; revision: number }
export interface SignInput { url: string; token?: string; revision: number }
export interface SignQuotaResult { quota: SignQuota | null; quotaError?: string }
export interface SavedSignQuota extends SignQuotaResult { configured: boolean }
export interface SignTestResult extends SignQuotaResult { healthy: boolean; profile: string; profiles: SignStatus['profiles'] }
export interface MusicSettings { musicSignUrl: string; defaultUrl: string; revision: number }
export interface AuthSession { csrf: string; username: string }
export type LoginChallenge = { id: string; expiresAt: number } & (
  | { kind: 'captcha'; url: string; uin: number }
  | { kind: 'sms_request'; phoneNum: string | null; uplink: boolean; receive: boolean }
  | { kind: 'sms_issue'; stage: 'query_verify_list' | 'query_verify_method' | 'check_verify_type' | 'submit_verify_uin' | 'get_security_sms' | 'check_security_sms';
      method: 'receive' | 'uplink' | 'uin_uplink' | null; remoteCode: number; message?: string; retryAt?: number }
  | { kind: 'verify_uin' }
  | { kind: 'sms'; phoneNum: string | null; resendAt: number; invalid: boolean; message?: string }
  | { kind: 'uplink_sms'; phoneNum: string | null; sendTo: string; sms: string; retryAt: number; message?: string }
  | { kind: 'device_choice'; sms: boolean }
  | { kind: 'device'; url: string }
);
export type LoginAnswer =
  | { kind: 'send_sms' | 'request_uplink' | 'retry_sms' | 'check_uplink' | 'dismiss_sms' | 'device' | 'choose_sms' }
  | { kind: 'sms'; code: string }
  | { kind: 'verify_uin'; uin: string }
  | { kind: 'captcha'; ticket: string; randstr: string };
let csrf: string | undefined;
export function setCsrf(value?: string) { csrf = value; }
export class ApiError extends Error {
  constructor(public status: number, message: string, public code?: string,
    public signingRejection?: InstanceStatus['signingRejection']) { super(message); }
}
function messageOf(body: unknown, status: number): string {
  if (body && typeof body === 'object') {
    const o = body as Record<string, unknown>;
    if (o.error && typeof o.error === 'object') return messageOf(o.error, status);
    for (const key of ['message', 'detail', 'error', 'code', 'title']) if (typeof o[key] === 'string') return o[key] as string;
  }
  return status === 401 ? '管理会话已失效，请重新登录。' : `请求失败（HTTP ${status}）`;
}
export async function requestResponse(path: string, options: RequestInit & { timeoutMs?: number } = {}): Promise<Response> {
  const headers = new Headers(options.headers);
  const method = (options.method ?? 'GET').toUpperCase();
  if (!['GET', 'HEAD'].includes(method)) {
    headers.set('X-Tong-Admin', '1');
    if (csrf) headers.set('X-CSRF-Token', csrf);
  }
  if (typeof options.body === 'string') headers.set('Content-Type', 'application/json');
  const { timeoutMs = 45_000, ...init } = options;
  const timeout = AbortSignal.timeout(timeoutMs);
  const response = await fetch(`${API_ROOT}${path}`, {
    ...init, method, headers, credentials: 'same-origin', cache: 'no-store',
    signal: options.signal ? AbortSignal.any([options.signal, timeout]) : timeout,
  });
  if (!response.ok) {
    const body: unknown = await response.json().catch(() => null);
    if (response.status === 401 && path !== '/auth/login') {
      setCsrf(); window.dispatchEvent(new Event('tong:unauthorized'));
    }
    const message = messageOf(body, response.status);
    const detail = isObject(body) && isObject(body.error) ? body.error : body;
    const code = isObject(detail) && typeof detail.code === 'string' ? detail.code : message;
    const rejection = isObject(detail) ? detail.signingRejection : undefined;
    throw new ApiError(response.status, message, code, isStoreRejection(rejection) ? rejection : undefined);
  }
  return response;
}
export async function request<T>(path: string, options: RequestInit & { timeoutMs?: number } = {}, blob = false): Promise<T> {
  const response = await requestResponse(path, options);
  if (blob) return await response.blob() as T;
  if (response.status === 204 || response.headers.get('content-length') === '0') return undefined as T;
  const text = await response.text();
  return (text ? JSON.parse(text) : undefined) as T;
}
const post = <T>(path: string, value?: unknown, blob = false) => request<T>(path, { method: 'POST', body: value === undefined ? undefined : JSON.stringify(value) }, blob);
const instancePath = (id: string) => `/instances/${encodeURIComponent(id)}`;
// 只消费管理接口生成的诊断，不从原始错误正文或远端提示拼装原因。
function isStoreRejection(value: unknown): value is NonNullable<InstanceStatus['signingRejection']> {
  return isObject(value) && value.code === 'SIGNING_HTTP_OUTCOME_UNKNOWN'
    && value.diagnosticCode === 'SIGNING_STORE_ERROR' && value.remoteCode === 'STATE_IO'
    && value.route === 'create-context' && value.action == null && value.platform === 'linux'
    && value.httpStatus === 503 && value.remoteApiCode === 1503 && typeof value.attempt === 'number'
    && typeof value.reason === 'string' && value.reason.length > 0 && value.reason.length <= 128
    && !/[\r\n]/.test(value.reason);
}
function isObject(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}
export function catalogDescriptor(action: OneBotCatalogAction): ActionDescriptor {
  const parameters = Object.fromEntries((action.params ?? []).map(param => [param.name, {
    type: param.type,
    required: param.required ?? false,
    ...(Object.hasOwn(param, 'default') ? { default: param.default } : {}),
    ...((param.desc ?? param.description) ? { description: param.desc ?? param.description } : {}),
    ...(param.role ? { role: param.role } : {}),
    ...(param.values ? { values: param.values } : {}),
    ...(param.schema ? { schema: param.schema } : {}),
  }]));
  const sample = (action.examples ?? []).find(example => isObject(example.params));
  return {
    action: action.name,
    category: action.category, readOnly: action.readOnly, stream: action.stream,
    invariants: action.invariants, examples: action.examples,
    description: action.summary ?? action.returns ?? action.name,
    parameters,
    example: { action: action.name, params: sample?.params ?? {} },
    returns: action.returnsSchema ?? action.returns ?? null,
    ...(action.returnsSchema && action.returns ? { returnsDescription: action.returns } : {}),
    ...(action.aliases?.length ? { aliases: action.aliases } : {}),
    ...(action.coverage ? { coverage: action.coverage } : {}),
    ...(action.reason ? { reason: action.reason } : {}),
  };
}
export const api = {
  session: () => request<Session>('/session'),
  login: (username: string, password: string) => post<{ csrf: string; username: string }>('/auth/login', { username, password }),
  setup: (username: string, password: string) => post<AuthSession & { initialized: boolean }>('/setup', { username, password }),
  changePassword: (currentPassword: string, newPassword: string) => post<void>('/auth/password', { currentPassword, newPassword }),
  signSettings: () => request<SignSettings>('/settings/sign'),
  signQuota: () => request<SavedSignQuota>('/settings/sign/quota', { timeoutMs: 10_000 }),
  musicSettings: () => request<MusicSettings>('/settings/music'),
  saveMusicSettings: (value: Pick<MusicSettings, 'musicSignUrl' | 'revision'>) => request<MusicSettings>('/settings/music', { method: 'PUT', body: JSON.stringify(value) }),
  saveSignSettings: (value: SignInput) => request<SignSettings>('/settings/sign', { method: 'PUT', body: JSON.stringify(value) }),
  testSignSettings: (value: SignInput, signal?: AbortSignal) => request<SignTestResult>('/settings/sign/test', { method: 'POST', body: JSON.stringify(value), signal, timeoutMs: 12_000 }),
  logout: () => post<void>('/auth/logout'),
  instances: () => request<InstanceStatus[]>('/instances'),
  create: (displayName: string, profile: string, deviceName?: string) => post<InstanceStatus>('/instances', { displayName, profile, deviceName: deviceName || undefined }),
  update: (id: string, value: { displayName?: string; deviceName?: string; packetDebug?: boolean; rosterCache?: boolean }) => request<InstanceStatus>(instancePath(id), { method: 'PATCH', body: JSON.stringify(value) }),
  deleteInstance: (id: string) => request<void>(instancePath(id), { method: 'DELETE' }),
  command: (id: string, command: 'start' | 'renew-qr' | 'stop' | 'logout') => post<void>(`${instancePath(id)}/${command}`),
  passwordLogin: (id: string, uin: string, password: string) =>
    post<void>(`${instancePath(id)}/password-login`, { uin, password }),
  verification: (id: string, signal?: AbortSignal) =>
    request<{ challenge: LoginChallenge | null }>(`${instancePath(id)}/verification`, { signal }),
  verify: (instance: string, id: string, answer: LoginAnswer) =>
    post<void>(`${instancePath(instance)}/verification`, { id, answer }),
  qr: async (id: string, signal?: AbortSignal): Promise<Blob | null> => {
    const response = await requestResponse(`${instancePath(id)}/qr`, { signal });
    if (response.status === 202 || response.status === 204) return null;
    if (response.headers.get('content-type')?.split(';')[0].trim().toLowerCase() !== 'image/png') throw new ApiError(response.status, 'QR_RESPONSE_INVALID', 'QR_RESPONSE_INVALID');
    return response.blob();
  },
  catalog: async () => (await request<OneBotCatalogAction[]>('/catalog')).map(catalogDescriptor),
  call: (instanceId: string, action: string, params: Record<string, unknown>) => post<OneBotResponse>('/debug/call', { instanceId, action, params }),
  upload: (file: File) => { const body = new FormData(); body.append('file', file); return request<{ file: string; size: number; mediaType: string }>('/debug/upload', { method: 'POST', body }); },
  logs: () => request<QqLog[]>('/logs'),
  nodes: () => request<NodeStatus[]>('/nodes'),
  connections: () => request<ConnectionView[]>('/onebot/connections'),
  defaultConnections: () => request<DefaultConnections>('/onebot/defaults'),
  saveDefaultConnections: (value: DefaultConnectionsInput) => request<DefaultConnections>('/onebot/defaults', { method: 'PUT', body: JSON.stringify(value) }),
  createConnection: (value: ConnectionInput) => post<ConnectionView>('/onebot/connections', value),
  updateConnection: (id: string, value: ConnectionInput & { revision: number }) => request<ConnectionView>(`/onebot/connections/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(value) }),
  deleteConnection: (id: string, revision: number) => request<void>(`/onebot/connections/${encodeURIComponent(id)}`, { method: 'DELETE', body: JSON.stringify({ revision }) }),
  signStatus: () => request<SignStatus>('/sign/status'),
  export: (id: string, password: string) => post<Blob>(`${instancePath(id)}/export`, { password, stopSource: true }, true),
  resume: (id: string) => post<void>(`${instancePath(id)}/resume`),
  preview: (file: File, password: string) => {
    const body = new FormData(); body.append('file', file); body.append('password', password);
    return request<MigrationPreview>('/migration/preview', { method: 'POST', body });
  },
  import: (previewId: string) => post<InstanceStatus>('/migration/import', { previewId }),
};
const statusErrors: Record<string, string> = {
  admin_initialization_invalid: '账号只能包含字母、数字、下划线、点和短横线；密码至少 12 个字符，最多 256 字节。',
  admin_already_initialized: '管理员已创建，请返回登录。',
  admin_login_failed: '账号或密码不正确。',
  admin_session_required: '管理会话已失效，请重新登录。',
  admin_csrf_rejected: '页面会话已更新，请刷新后重试。',
  admin_login_rate_limit: '尝试次数过多，请一分钟后重试。',
  admin_origin_rejected: '访问地址与管理台配置不一致，请使用部署时配置的地址。',
  sign_url_invalid: '请填写签名服务的 HTTP(S) 根地址，不要包含账号、查询参数或接口路径。',
  music_sign_url_invalid: '请填写完整的 HTTP(S) 音卡 API 地址，可包含接口路径和查询参数，不支持用户名、密码或片段。',
  music_revision_conflict: '音卡配置已被其他页面修改，请重新读取后再保存。',
  music_segment_invalid: '音卡参数无效：请提供平台和歌曲 ID，或完整的链接、音频地址和标题。',
  music_sign_http_rejected: '音卡 API 返回失败状态，请检查服务和 API 地址中的密钥。',
  music_sign_http_io: '无法连接音卡 API，请检查地址及网络。',
  music_sign_timeout: '音卡 API 请求超时。',
  music_sign_card_invalid: '音卡 API 未返回有效的 JSON 卡片。',
  music_sign_card_size: '音卡 API 返回的卡片超过 64 KiB 限制。',
  connection_url_invalid: '签名服务地址无效，请填写 HTTP(S) 根地址。',
  credential_invalid: 'Tong.sign 密钥需要 4–256 位可见 ASCII 字符。',
  sign_protocol_removed: '旧签名协议已移除，请重新配置 Tong.sign 地址和密钥。',
  sign_token_required: '请填写签名密钥；更换地址时需要重新填写。',
  sign_revision_conflict: '签名配置已被其他页面更新，请重新读取后保存。',
  stop_accounts_before_connection_change: '请先停止所有正在运行的账号，再修改签名服务。',
  signing_server_disconnected: '无法连接签名服务，请检查地址和服务状态。',
  signing_server_timeout: '签名服务连接超时，请检查网络后重试。',
  signing_unauthorized: '签名服务拒绝认证，请检查密钥。',
  signing_quota_required: '个人 Key 尚无账号额度，请先在 Tong.sign 用户页面申请。',
  signing_quota_exceeded: '账号额度已用完，请解绑闲置账号或联系管理员增加额度。',
  signing_account_revoked: '签名授权已撤销，请检查当前 Key 和账号绑定。',
  signing_identity_required: '登录身份尚未确认，不能使用账号签名。',
  device_profile_mismatch: '设备与实例的 QQ 协议不匹配，请保留原数据并创建独立实例。',
  session_profile_mismatch: '迁移文件中的票据与设备协议不匹配。更换协议请创建新实例并重新登录。',
  mac_device_guid_mismatch: 'Mac SDK 的设备 GUID 与保存数据不一致，请恢复配对的签名服务缓存。',
  mac_service_contract_mismatch: 'Mac SDK 契约或检测策略不匹配，请检查 Tong.sign 版本。',
  mac_login_entry_unsupported: '此 Mac 登录分支尚未实现，请保留数据并使用已支持的登录流程。',
  mac_signature_bypass_unsupported: '当前 Mac SDK 的短签名模式尚未接入，已停止本次发送。',
  signing_handle_expired: '签名任务句柄已过期，当前请求不会重新发送。',
  signing_http_outcome_unknown: '签名 HTTP 操作结果尚未确认，已停止发送并保留原请求对账。',
  signing_owner_unresolved: '此设备仍有未确认的签名操作，请先处理原实例的未知状态。',
  signing_resource_exhausted: '签名服务台账或资源额度已耗尽，请停止实例并处理服务容量。',
  signing_device_busy: '此设备的签名上下文仍被占用。请停止使用同一设备的旧 Bot 实例；异常退出后需等待签名服务回收旧上下文，再重新登录。',
  signing_device_store_busy: '签名服务中的设备状态被锁定，请检查签名服务是否重复运行或遗留状态锁。',
  signing_device_binding_mismatch: '签名服务保存的设备绑定不匹配，请检查签名服务的设备状态。',
  signing_remote_rejected: '签名服务拒绝了请求。请在 QQ 日志中搜索 sign-http，查看操作、业务码和签名服务请求 ID。',
  signing_login_state: '登录操作与签名服务当前阶段不符，请核对登录顺序。',
  signing_login_required: '签名服务尚未确认登录成功。',
  signing_identity_mismatch: '签名身份与当前账号不匹配，请检查设备绑定。',
  signing_generation_mismatch: '签名上下文或连接代次不匹配。',
  signing_pending_request: '仍有签名请求等待处理。',
  signing_store_error: '请检查签名服务的设备存储及访问权限。',
  signing_profile_mismatch: '客户端版本与签名上下文不一致。',
  onebot_revision_conflict: '配置版本已变更，请读取最新版本后重试',
  onebot_name_conflict: '同一配置范围内已有此名称，请更换连接名称',
  onebot_port_conflict: '端口已被其他已启用连接占用，请更换端口或停用该连接',
  onebot_connection_not_found: '连接已不存在，请刷新列表',
  onebot_kind_immutable: '连接类型不可修改，请新建另一类型的连接',
  onebot_name_invalid: '连接名称需为 1–64 个字符且不含控制字符',
  onebot_kind_invalid: '不支持此连接类型', onebot_revision_invalid: '配置版本无效，请刷新后重试',
  onebot_interval_invalid: '心跳需为 5–3600 秒，重连 1–300 秒，超时 1–120 秒',
  onebot_token_invalid: '令牌仅支持可见 ASCII 字符且不含空格',
  onebot_secret_invalid: '密钥格式无效，最多 4096 字符且不含控制字符',
  onebot_listener_invalid: '监听地址需为 IPv4 或 IPv6，端口为 1024–65535',
  onebot_url_invalid: '目标地址无效，不能包含用户名、密码、查询参数或片段',
  onebot_unused_field: '当前连接类型不支持此配置字段',
  onebot_global_reverse_ws_only: '只有反向 WS 连接可以配置为全局（所有账号）；其他连接类型必须选择具体账号。',
  onebot_defaults_invalid: '默认节点配置无效，请检查节点字段并重新读取',
  onebot_default_id_invalid: '默认节点标识无效或重复，请重新读取后再编辑',
  onebot_port_exhausted: '默认监听端口起始值过高，无法分配空闲端口，请降低模板端口',
  onebot_config_too_large: '连接配置超过服务端存储限制', onebot_config_link_rejected: '连接配置存储路径校验失败',
  onebot_bind_failed: '监听启动失败，请检查端口占用和监听地址',
  onebot_manager_stopped: '连接管理服务已停止',
  sign_not_configured: '签名服务配置缺失', sign_service_unavailable: '签名服务暂不可用',
  sign_capability_rejected: '签名服务能力校验失败', sign_profile_unavailable: '所选 QQ 协议不可用，请检查 Tong.sign 完整能力；Mac SDK 要求签名服务运行于 Linux x64。',
  sign_security_source_unavailable: '签名服务安全认证不可用', sign_mac_policy_mismatch: 'macOS 签名策略不匹配',
  sign_lease_interval_missing: '签名服务未返回租约间隔', sign_lease_interval_invalid: '签名服务租约间隔无效',
  sign_lease_rejected: '签名服务拒绝租约请求', sign_response_invalid: '签名服务响应格式无效',
  sign_lease_close_unconfirmed: '签名服务租约关闭结果未确认',
  qq_login_rejected: 'QQ 拒绝登录', qq_registration_failed: 'QQ 上线注册失败',
  qq_kicked: 'QQ 账号被强制下线', qq_transport_failed: 'QQ 连接通信失败', qq_logout_unconfirmed: 'QQ 退出结果未确认',
  reconnect_limit_reached: '重连次数已达上限', operation_timeout: '操作超时',
  protocol_operation_unsupported: '当前协议不支持此操作', protocol_operation_failed: '协议操作失败',
  runtime_not_started: '实例尚未启动', already_online: '账号已在线',
  connection_not_configured: '请先在系统设置中配置签名服务',
  sso_authentication_mismatch: '保存的登录态未通过认证，请选择“重新扫码登录”，使用原 QQ 账号扫码确认',
  packet_debug_io: '数据包记录写入失败，请检查服务器磁盘空间和目录权限后重新保存 Debug 设置',
  packet_debug_queue_full: '数据包记录速度跟不上收发速度，记录已停止；请检查磁盘后重新保存 Debug 设置',
  packet_debug_writer: '数据包记录线程不可用，请重新保存 Debug 设置以重试',
  login_qr_required: '需要扫码登录，请选择“重新扫码登录”',
  tong_sign_fresh_qr_required: '需要重新建立登录态，请选择“重新扫码登录”，使用原 QQ 账号扫码确认',
  account_not_found: '实例已不存在，请刷新列表', session_store_busy: '实例数据正被其他进程使用，请停止该进程后重试',
  account_already_exists: '此 QQ 已有登录态，不能重复导入',
  account_already_online: '此 QQ 已在线。如需重新登录，请先停止在线实例。',
  account_login_state_invalid: '首次登录成功记录损坏，请保留实例数据并检查服务器存储',
  qr_existing_owner_state: '此实例已有登录票据，请选择“重新扫码登录”',
  easy_login_a1_missing: '保存的登录态缺少恢复凭证，请选择“重新扫码登录”',
  qr_expired: '二维码已过期，请重新获取二维码', qr_cancelled: '手机已取消登录，请重新获取二维码',
  qr_response_invalid: '二维码响应格式无效，请检查服务地址',
  login_sso_rejected: 'QQ 拒绝了登录请求，请重新尝试',
  login_account_mismatch: '登录账号与此实例绑定的 QQ 不一致',
  login_sso_encryption_invalid: 'QQ 登录响应的加密方式异常，已停止登录',
  login_sso_account_missing: 'QQ 登录响应的外层缺少账号信息，无法确认登录身份',
  login_sso_account_mismatch: 'QQ 登录响应的外层账号与本次登录的 QQ 号不一致，已停止登录',
  login_header_account_missing: 'QQ 登录响应头中的账号信息不完整，无法确认登录身份',
  login_header_account_mismatch: 'QQ 登录响应头中的账号与本次登录的 QQ 号不一致，已停止登录',
  login_result_account_missing: 'QQ 登录结果中缺少有效的 QQ 号，无法确认登录身份',
  login_result_account_mismatch: 'QQ 登录结果中的账号与本次登录的 QQ 号不一致，已停止登录',
  login_verification_account_mismatch: '安全验证页面的账号与本次登录的 QQ 号不一致，已停止登录',
  account_uin_invalid: '请输入有效的 QQ 号',
  login_password_required: '请输入有效的 QQ 密码',
  login_password_invalid: 'QQ 号或密码错误，请核对后重试',
  login_password_refused: 'QQ 暂不允许此账号使用密码登录，请尝试扫码登录',
  login_password_rejected: 'QQ 拒绝了密码登录，请在手机 QQ 检查账号状态或使用扫码登录',
  login_system_failed: 'QQ 登录返回系统错误（140022002），请稍后重试或改用扫码登录',
  login_new_device_system_failed: '设备验证后，QQ 在新设备登录阶段返回系统错误（140022002）。请稍后重试或改用扫码登录',
  login_account_protected: '请先在手机 QQ 完成账号安全检查',
  login_rate_limited: '验证次数过多，请稍后再试',
  login_challenge_expired: '本次验证已失效，请查看最新验证或重新登录',
  login_challenge_limit: '本次登录的验证步骤过多，请重新登录',
  login_cookie_invalid: 'QQ 未接受本次验证凭据，请重新登录',
  login_challenge_cookie_expired: 'QQ 提示本次身份验证凭据已失效，请重新登录',
  login_cookie_expired: 'QQ 提示登录凭据已过期，请重新登录',
  login_cookie_limit: '本次验证凭据已达到 QQ 的使用次数上限，请稍后重新登录',
  login_challenge_invalid: 'QQ 返回的验证信息不完整，请重新登录',
  login_challenge_unsupported: '密码登录暂不支持 QQ 要求的验证方式，本次登录已停止',
  login_verify_uin_mismatch: 'QQ 号与本次登录的账号不一致，请核对后重新输入',
  login_sms_unavailable: 'QQ 未提供可用的短信验证方式，本次登录已停止',
  login_sms_signer_unavailable: '签名服务不支持本次短信验证，请更新 Tong.sign 后重新登录',
  login_sms_interrupted: 'QQ 已中断短信验证，请稍后重新登录',
  login_sms_continue: 'QQ 要求进一步验证身份，本次登录已停止',
  login_sms_retryable: '本次短信验证未完成，请稍后重新登录',
  login_challenge_mismatch: '验证步骤已变化，请刷新后重试',
  login_captcha_invalid: '请填写完整的人机验证结果',
  login_captcha_rejected: '人机验证未通过，请重新登录',
  login_sms_format: '短信验证码应为 6 位数字',
  login_sms_invalid: '短信验证码错误，请核对后重试',
  login_sms_expired: '短信验证码已失效，请重新登录',
  login_sms_refused: 'QQ 暂未允许短信验证，请稍后重试',
  login_sms_cooldown: '请等倒计时结束后再试',
  login_sms_response_invalid: '无法确认 QQ 返回的短信验证信息，请重新登录',
  login_device_failed: '无法取得 QQ 新设备验证结果，请取消本次登录后重试',
  login_uplink_sms_pending: 'QQ 尚未收到短信，请稍后再次检查',
  login_uplink_sms_cooldown: '请等倒计时结束后再检查短信',
  login_uplink_sms_rejected: 'QQ 未通过短信验证，请核对发送手机号、收件号码和短信内容',
  qr_unavailable: '二维码不可用', qr_not_ready: '二维码尚未就绪', qr_codeexpired: '二维码已过期',
  qr_canceled: '已取消扫码登录', qr_invalid: '二维码已失效',
  device_utf8_limit: '设备名称或型号超过 UTF-8 字节限制',
};
function statusErrorLabel(code: string) {
  const key = code.toLowerCase();
  return statusErrors[key] ?? (/^qq_login_rejected_-?\d+$/.test(key) ? 'QQ 拒绝登录' :
    /^(tong_|macos_)/.test(key) ? '签名服务运行异常' : undefined);
}
export function signingSummary(data: Record<string, unknown>, code?: string | null) {
  const { action, route, httpStatus, remoteApiCode, remoteCode } = data;
  return [action || route, typeof httpStatus === 'number' && `HTTP ${httpStatus}`,
    typeof remoteApiCode === 'number' && `业务码 ${remoteApiCode}`,
    remoteCode !== 'UNRECOGNIZED_REMOTE_ERROR' && remoteCode !== code && remoteCode,
  ].filter(value => typeof value === 'string' && value).join(' · ');
}
export function statusError(code: string, rejection?: InstanceStatus['signingRejection']) {
  if (rejection?.code === code) {
    // 排查建议不能替代上游的结果未知提示，也不能据此提示用户重新发送。
    const uncertain = code === 'SIGNING_HTTP_OUTCOME_UNKNOWN' && rejection.diagnosticCode;
    const advice = uncertain ? `${rejection.reason}\n${statusErrorLabel(code)}\n` : `${rejection.reason} · `;
    return `${advice}${signingSummary(rejection, code)}（${code}）`;
  }
  return `${statusErrorLabel(code) ?? '运行状态异常'}（${code}）`;
}
export function errorText(error: unknown) {
  if (error && typeof error === 'object' && 'name' in error) {
    if (error.name === 'TimeoutError') return '请求超时，请检查网络后重试。';
    if (error.name === 'AbortError') return '已取消等待。';
  }
  if (!(error instanceof Error)) return '操作失败，请重试。';
  if (error instanceof TypeError) return '网络连接失败，请检查服务和网络后重试。';
  if (error instanceof ApiError && error.code && statusErrorLabel(error.code)) return statusError(error.code, error.signingRejection);
  if (error instanceof ApiError && error.status === 401) return '管理会话已失效，请重新登录。';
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
