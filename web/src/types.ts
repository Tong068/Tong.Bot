export interface DeviceIdentity {
  name: string; model: string; guidHex: string; androidId: string; qimei: string; signDeviceId: string; bound: boolean;
}
export interface InstanceStatus {
  id: string; displayName: string; profile: string; device: DeviceIdentity;
  uin: number; nickname: string; state: string; connected: boolean; online: boolean;
  tokenReady: boolean; signHealthy: boolean; error: string | null; hasTickets: boolean;
  oneBotState?: string; oneBotConnected?: boolean; oneBotAvailable?: boolean; signConfigured?: boolean;
}
export interface QqLog {
  time: string; instanceId: string; account: number; direction: string; kind: string;
  chatType: string; chatId: number; chatName: string; senderId: number; senderName: string;
  summary: string; code?: string | null;
}
export interface DiagnosticEvent {
  sequence: number; time: string; kind: string; instanceId: string | null; data: unknown;
}
export interface ActionDescriptor {
  action: string; description: string; parameters: Record<string, unknown>;
  example: Record<string, unknown>; returns: Record<string, unknown>;
}
export interface Session { authenticated: boolean; csrf?: string; username?: string; initialized?: boolean }
export interface MigrationPreview {
  previewId: string; account: string; profile: string; deviceName: string; conditions: string[];
}
export interface OneBotResponse { status: string; retcode: number; data: unknown; message?: string; wording?: string; echo?: unknown }
export interface NodeStatus {
  id?: string; name?: string; kind?: string; type?: string; state?: string; status?: string;
  configured?: boolean; healthy?: boolean; connected?: boolean; error?: string | null;
  transport?: string; instanceId?: string | null;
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
export interface SignStatus {
  configured: boolean; healthy: boolean; error: string | null; hostOs?: string | null; hostArch?: string | null;
  profiles: { profile: string; available: boolean; transport: string }[];
}
export const PROFILES = [
  { value: 'linux-x64-3.2.35-54395', label: 'Linux · 3.2.35 (54395)' },
  { value: 'macos-x64-7.0.3-54395', label: 'macOS · 7.0.3 (54395)' },
];
