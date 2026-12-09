import { GLOBAL_INSTANCE_ID } from './connectionModel';
import type { ConnectionView, NodeStatus } from './types';

export function isForwardListener(node: NodeStatus) {
  return node.transport === 'http_api' || node.transport === 'forward_ws';
}
export function nodeAvailable(node: NodeStatus) {
  return node.state === 'connected' || (node.state === 'partial' && node.connected === true) || (isForwardListener(node) && node.state === 'listening');
}
export function instanceOneBotStatus(instanceId: string, nodes: NodeStatus[]) {
  const related = nodes.filter(node => node.instanceId === instanceId);
  const connected = related.filter(node => node.state === 'connected');
  const httpAvailable = related.some(node => node.transport === 'http_api' && node.state === 'listening');
  const wsAvailable = related.some(node => node.transport === 'forward_ws' && node.state === 'listening');
  const available = connected.length > 0 || httpAvailable || wsAvailable;
  const state = connected.length ? `${connected.length} 节点已连接` : httpAvailable ? 'HTTP 接口可用' : wsAvailable ? 'WebSocket 监听中' :
    related.some(node => node.state === 'error') ? '节点异常' : related.length && related.every(node => node.state === 'disabled') ? '未启用' :
      related.length ? '未连接' : '未配置节点';
  return { available, state };
}
/** Global reverse WS rows report per-account sockets; the summary must never enter exact-account logic. */
export function connectionStatusNodes(connection: Pick<ConnectionView, 'instanceId' | 'status'>): NodeStatus[] {
  const status = connection.status;
  if (!status) return [];
  if (connection.instanceId !== GLOBAL_INSTANCE_ID) return [status];
  return Array.isArray(status.accounts) ? status.accounts : [];
}
export function connectionNodes(connections: Pick<ConnectionView, 'instanceId' | 'status'>[]): NodeStatus[] {
  return connections.flatMap(connection => connectionStatusNodes(connection));
}
