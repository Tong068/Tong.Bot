import { Notice } from '@/ui';
export function DeliveryNotice({ value }: { value: unknown }) {
  if (!value || typeof value !== 'object') return null;
  const p = value as Record<string, unknown>;
  const unknown = [p.delivery, p.upload_delivery, p.previous_delivery].includes('unknown') || /outcome_unknown/.test(String(p.message ?? ''));
  const accepted = p.status === 'failed' && [p.delivery, p.previous_delivery, p.upload_delivery, p.upload_batch_delivery, p.batch_delivery].some(v => v === 'server-accepted' || v === 'partially-accepted');
  return <>{unknown && <Notice kind="warning">执行结果未知。请先核对实际结果和回执，避免重复发送或重复上传。</Notice>}{accepted && <Notice kind="warning">已有阶段被服务器接受。请核对返回的资源、消息或已完成操作，再决定后续动作。</Notice>}</>;
}
