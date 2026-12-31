export interface DeviceIdentity {
  name: string; model: string; guidHex: string; androidId: string; qimei: string; signDeviceId: string; bound: boolean;
}
export type SigningRejection = {
  code: string; diagnosticCode?: string; reason: string; httpStatus: number; remoteApiCode: number | null;
  remoteCode: string; remoteRequestId?: string | null; route: string;
  action?: string | null; platform?: string | null; attempt: number;
};
export interface InstanceStatus {
  id: string; displayName: string; profile: string; device: DeviceIdentity;
  uin: number; nickname: string; state: string; connected: boolean; online: boolean;
  tokenReady: boolean; signHealthy: boolean; error: string | null; hasTickets: boolean;
  signingRejection?: SigningRejection | null;
  pendingLogin?: boolean;
  transferSuspended?: boolean;
  packetDebug?: boolean;
  packetDebugStatus?: { enabled: boolean; recording: boolean; error: string | null; packets: number; bytes: number; failedPackets?: number; directory: string } | null;
  rosterCache?: boolean;
  oneBotState?: string; oneBotConnected?: boolean; oneBotAvailable?: boolean; signConfigured?: boolean;
  signState?: SignStatus['state'];
}
export interface QqLog {
  eventId?: string; streamId?: string;
  time: string; instanceId: string; account: number; direction: string; kind: string;
  chatType: string; chatId: number; chatName: string; senderId: number; senderName: string;
  summary: string; content?: string | null; code?: string | null;
  level?: 'TRACE' | 'DEBUG' | 'INFO' | 'WARN' | 'ERROR'; category?: string; operation?: string;
  accountName?: string; requestId?: string; parentRequestId?: string; durationMs?: number | null; hint?: string | null;
  repeatCount?: number; details?: Record<string, unknown>;
}
export interface DiagnosticEvent {
  streamId?: string;
  sequence: number; time: string; kind: string; instanceId: string | null; data: unknown;
  log?: QqLog | null;
}
export interface ActionDescriptor {
  category?: string; readOnly?: boolean; stream?: boolean; invariants?: string[];
  examples?: { summary?: string; notes?: string; params?: Record<string, unknown> }[];
  action: string; description: string; parameters: Record<string, unknown>;
  example: Record<string, unknown>; returns: unknown;
  returnsDescription?: string;
  aliases?: string[]; coverage?: string; reason?: string;
}
export interface OneBotCatalogActionParameter {
  name: string; type?: string; required?: boolean; default?: unknown;
  desc?: string; description?: string; role?: string; schema?: Record<string, unknown>;
  values?: (string | number)[];
}
export interface OneBotCatalogAction {
  category?: string; readOnly?: boolean; stream?: boolean; invariants?: string[];
  name: string; aliases?: string[]; summary?: string; returns?: string;
  params?: OneBotCatalogActionParameter[];
  examples?: { summary?: string; notes?: string; params?: Record<string, unknown> }[];
  returnsSchema?: unknown; coverage?: string; reason?: string;
}
export interface Session { authenticated: boolean; csrf?: string; username?: string; initialized?: boolean }
export interface MigrationPreview {
  previewId: string; account: string; profile: string; deviceName: string; conditions: string[];
}
export interface OneBotResponse {
  status: string; retcode: number; data: unknown; message?: string; wording?: string; echo?: unknown;
  delivery?: string; upload_delivery?: string; batch_delivery?: string; upload_batch_delivery?: string; previous_delivery?: string;
}
export interface NodeStatus {
  id?: string; name?: string; kind?: string; type?: string; state?: string; status?: string;
  configured?: boolean; healthy?: boolean; connected?: boolean; error?: string | null;
  transport?: string; instanceId?: string | null;
  /** Global reverse WS rows report a per-account summary; use `accounts` for exact-account logic. */
  connectionId?: string; accountName?: string; uin?: string; online?: boolean;
  accounts?: NodeStatus[]; accountCount?: number; onlineCount?: number; connectedCount?: number;
  waitingCount?: number; errorCount?: number; connections?: number;
  [key: string]: unknown;
}
export type ConnectionKind = 'http_api' | 'forward_ws' | 'reverse_ws' | 'http_post';
export interface ConnectionFields {
  name: string; instanceId: string; kind: ConnectionKind; enabled: boolean;
  host: string; port: number; url: string; heartbeatSeconds: number; reconnectSeconds: number;
  requestTimeoutSeconds: number; reportSelfMessage: boolean;
}
export interface ConnectionView extends ConnectionFields {
  id: string; hasAccessToken: boolean; hasHttpSecret: boolean; revision: number; status: NodeStatus | null;
}
export interface ConnectionInput extends ConnectionFields {
  revision?: number; accessToken?: string; httpSecret?: string;
}
export interface DefaultConnections {
  revision: number; connections: ConnectionView[];
}
export interface DefaultConnectionsInput {
  revision: number; connections: (ConnectionInput & { id: string })[];
}
export type SignQuota =
  | { kind: 'personal'; quota: number; used: number; remaining: number; any_account: false }
  | { kind: 'personal'; quota: number; used: number; remaining: null; any_account: true }
  | { kind: 'shared'; quota: null; used: null; remaining: null; any_account: true };
export interface SignStatus {
  quota?: SignQuota | null;
  state?: 'unconfigured' | 'checking' | 'healthy' | 'unhealthy'; checkedAt?: number | null;
  configured: boolean; healthy: boolean; error: string | null; hostOs?: string | null; hostArch?: string | null;
  remoteHostOs?: string | null; remoteHostArch?: string | null;
  profiles: { profile: string; available: boolean; transport?: string; version?: string; reason?: string | null; clientImplemented?: boolean }[];
}
export const PROFILES = [
  { value: 'linux-x64-3.2.35-54395', label: 'Linux QQ · 3.2.35 (54395)' },
  { value: 'macos-x64-7.0.3-54395', label: 'Mac QQ · 7.0.3 (54395)' },
];
