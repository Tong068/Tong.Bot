import type { ConnectionFields, ConnectionInput, ConnectionKind, ConnectionView } from './types';

export const CONNECTION_KINDS: { kind: ConnectionKind; title: string; description: string }[] = [
  { kind: 'http_api', title: 'HTTP API', description: '监听 HTTP 请求，让应用调用此账号的 OneBot 接口。' },
  { kind: 'forward_ws', title: '正向 WS', description: '监听 WebSocket 连接，供应用调用接口并接收事件。' },
  { kind: 'reverse_ws', title: '反向 WS', description: '主动连接应用的 WebSocket 地址，断开后自动重连。' },
  { kind: 'http_post', title: 'HTTP 上报', description: '将此账号的事件发送到应用的 HTTP 接收地址。' },
];
export const isListener = (kind: ConnectionKind) => kind === 'http_api' || kind === 'forward_ws';
/** A reverse WS connection stored for every present and future account. */
export const GLOBAL_INSTANCE_ID = '*';
export const GLOBAL_SCOPE_LABEL = '全局 · 所有账号';
export const supportsGlobalScope = (kind: ConnectionKind) => kind === 'reverse_ws';
export const isGlobalScope = (value: Pick<ConnectionFields, 'kind' | 'instanceId'>) => value.instanceId === GLOBAL_INSTANCE_ID && supportsGlobalScope(value.kind);
/** Never keeps the global scope on a kind that cannot be global. */
export function defaultInstanceId(kind: ConnectionKind, instanceId: string, accountIds: string[]) {
  if (instanceId !== GLOBAL_INSTANCE_ID || supportsGlobalScope(kind)) return instanceId;
  return accountIds[0] ?? '';
}
export function switchConnectionKind(fields: ConnectionFields, kind: ConnectionKind, accountIds: string[]): ConnectionFields {
  return { ...connectionDefaults(kind, defaultInstanceId(kind, fields.instanceId, accountIds)), name: fields.name, enabled: fields.enabled };
}
export function connectionDefaults(kind: ConnectionKind, instanceId = ''): ConnectionFields {
  return { name: '', instanceId, kind, enabled: false, host: '127.0.0.1', port: kind === 'forward_ws' ? 3002 : 3001, url: '', heartbeatSeconds: 15, reconnectSeconds: 3, requestTimeoutSeconds: 15, reportSelfMessage: true };
}
// Explicit allowlist: response-only fields and old secrets never go into a PUT.
export function connectionFields(value: ConnectionFields): ConnectionFields {
  const { name, instanceId, kind, enabled, host, port, url, heartbeatSeconds, reconnectSeconds, requestTimeoutSeconds, reportSelfMessage } = value;
  return { name, instanceId, kind, enabled, host, port, url, heartbeatSeconds, reconnectSeconds, requestTimeoutSeconds, reportSelfMessage };
}
export function connectionAddress(value: ConnectionFields): string {
  if (!isListener(value.kind)) return value.url;
  const bare = value.host.replace(/^\[|\]$/g, '');
  const host = bare.includes(':') ? `[${bare}]` : bare;
  return `${value.kind === 'forward_ws' ? 'ws' : 'http'}://${host}:${value.port}/`;
}
export function validListenHost(host: string) {
  if (/^(?:\d{1,3}\.){3}\d{1,3}$/.test(host)) return host.split('.').every(part => Number(part) <= 255 && (part.length === 1 || part[0] !== '0'));
  if (!host.includes(':') || !/^[0-9a-fA-F:.]+$/.test(host)) return false;
  try { return new URL(`http://[${host}]/`).hostname.startsWith('['); } catch { return false; }
}
export function validConnectionUrl(value: string, kind: ConnectionKind) {
  if (/[?#\s\\\u0000-\u001f\u007f-\u009f]/.test(value)) return false;
  try {
    const url = new URL(value);
    const allowed = kind === 'reverse_ws' ? ['ws:', 'wss:'] : ['http:', 'https:'];
    const authority = value.split('://')[1]?.split('/')[0] ?? '';
    return allowed.includes(url.protocol) && !!url.hostname && !url.username && !url.password && !authority.includes('@');
  } catch { return false; }
}
export type SecretEdit = { mode: 'keep' | 'replace' | 'clear'; value: string };
export function createConnectionInput(fields: ConnectionFields, token: SecretEdit, secret: SecretEdit, original?: ConnectionView): ConnectionInput {
  return { ...connectionFields(fields), name: fields.name.trim(), host: fields.host.trim(), url: fields.url.trim(),
    ...(original ? { revision: original.revision } : {}),
    ...(token.mode === 'keep' ? {} : { accessToken: token.mode === 'clear' ? '' : token.value }),
    ...(secret.mode === 'keep' ? {} : { httpSecret: secret.mode === 'clear' ? '' : secret.value }),
  };
}
export function validateConnection(input: ConnectionInput): string {
  if (!input.name.trim() || input.name.length > 64 || /[\u0000-\u001f\u007f-\u009f]/.test(input.name)) return '连接名称需为 1–64 个字符，不能含控制字符，同一配置范围内不可重复。';
  if (input.instanceId === GLOBAL_INSTANCE_ID) {
    if (!supportsGlobalScope(input.kind)) return '只有反向 WS 连接可以配置为全局（所有账号），其他类型必须选择具体账号。';
  } else if (!input.instanceId) return supportsGlobalScope(input.kind) ? '请选择所属账号，或选择“全局 · 所有账号”。' : '请选择所属账号。';
  if (isListener(input.kind)) {
    if (!validListenHost(input.host)) return '监听地址必须是 IPv4 或 IPv6，不包含协议、端口或路径。';
    if (!Number.isInteger(input.port) || input.port < 1024 || input.port > 65535) return '监听端口必须在 1024–65535 之间。';
  } else if (input.url.length > 2048 || !validConnectionUrl(input.url, input.kind)) return `请输入有效的 ${input.kind === 'reverse_ws' ? 'ws:// 或 wss://' : 'http:// 或 https://'} 地址（最多 2048 字符），不可包含用户名、密码、查询参数或片段。`;
  for (const [name, value, min, max] of [['心跳间隔', input.heartbeatSeconds, 5, 3600], ['重连间隔', input.reconnectSeconds, 1, 300], ['请求超时', input.requestTimeoutSeconds, 1, 120]] as const) {
    if (!Number.isInteger(value) || value < min || value > max) return `${name}必须为 ${min}–${max} 秒的整数。`;
  }
  if (input.accessToken && /[^!-~]/.test(input.accessToken)) return '访问令牌仅支持可见 ASCII 字符，不含空格。';
  if (input.httpSecret && (input.httpSecret.length > 4096 || /[\u0000-\u001f\u007f-\u009f]/.test(input.httpSecret))) return 'HTTP 签名密钥最多 4096 个字符，不含控制字符。';
  return '';
}
export function newSecret() { return Array.from(crypto.getRandomValues(new Uint8Array(32)), byte => byte.toString(16).padStart(2, '0')).join(''); }
