import type { InstanceStatus, NodeStatus } from './types';

function missingSignNode(nodes: NodeStatus[]) {
  return nodes.some(node => /sign/i.test(String(node.kind ?? node.type ?? node.id ?? '')) && node.configured === false);
}
export function signMissing(instance: InstanceStatus, nodes: NodeStatus[] = []) {
  return instance.signConfigured === false || /SIGN.*(NOT_CONFIGURED|MISSING)|SIGN_NOT_SET/i.test(instance.error ?? '') || missingSignNode(nodes);
}
export function requiresQrLogin(code?: string | null) {
  return ['SSO_AUTHENTICATION_MISMATCH', 'LOGIN_QR_REQUIRED', 'TONG_SIGN_FRESH_QR_REQUIRED', 'EASY_LOGIN_A1_MISSING', 'QR_EXISTING_OWNER_STATE', 'QR_EXPIRED', 'QR_CANCELLED'].includes(code ?? '');
}
export function inQrPhase(instance: InstanceStatus) {
  return ['fetching-qr', 'waiting-for-scan', 'waiting-for-confirmation'].includes(instance.state);
}
export function needsQrLogin(instance: InstanceStatus) {
  return requiresQrLogin(instance.error) || (instance.hasTickets && (instance.pendingLogin === true || inQrPhase(instance)));
}

export type BatchAction = 'start' | 'stop' | 'delete';
export type Target = { instance: InstanceStatus; command: BatchAction | 'renew-qr' };

function active(item: InstanceStatus) {
  return item.online || item.connected || !['offline', 'stopped', 'logged_out', 'disconnected', 'error'].includes(item.state);
}

// 手动启动会替换同一 QQ 正在进行的登录，批量操作不能代替用户做这个选择。
export function batchPlans(selected: InstanceStatus[], instances: InstanceStatus[], nodes: NodeStatus[]) {
  const start: Target[] = [], stop: Target[] = [], remove: Target[] = [];
  const reasons = new Map<string, number>();
  const skip = (reason: string) => reasons.set(reason, (reasons.get(reason) ?? 0) + 1);
  const occupied = new Set(instances.filter(active).map(item => item.uin));
  const candidates = new Map<number, number>();
  const missingNode = missingSignNode(nodes);
  const missing = (item: InstanceStatus) => missingNode || signMissing(item);
  for (const item of selected) {
    if (item.uin && !item.transferSuspended && !active(item) && !missing(item)) {
      candidates.set(item.uin, (candidates.get(item.uin) ?? 0) + 1);
    }
  }
  for (const instance of selected) {
    remove.push({ instance, command: 'delete' });
    if (instance.transferSuspended) { skip('迁移已暂停'); continue; }
    if (active(instance)) {
      stop.push({ instance, command: 'stop' });
      skip(instance.online ? '已在线' : '正在连接或登录');
    } else if (missing(instance)) skip('缺少签名配置');
    else if (instance.uin && occupied.has(instance.uin)) skip('同一 QQ 已在其他实例运行');
    else if ((candidates.get(instance.uin) ?? 0) > 1) skip('同一 QQ 请只选一个实例');
    else start.push({ instance, command: needsQrLogin(instance) ? 'renew-qr' : 'start' });
  }
  return {
    start: { targets: start, skipped: [...reasons].map(([label, n]) => `${label} ${n} 个`).join('、') },
    stop: { targets: stop, skipped: selected.length > stop.length ? `已停止或迁移暂停 ${selected.length - stop.length} 个` : '' },
    delete: { targets: remove, skipped: '' },
  };
}
