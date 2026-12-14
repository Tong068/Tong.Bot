import { useCallback, useRef, useState } from 'react';
import { api, type SignQuotaResult } from './api';
import { useResource } from './workspaceData';

const reuseMs = 60_000;

export function useSignQuota() {
  const [enabled, setEnabled] = useState(false);
  const lastRead = useRef(0);
  const resource = useResource(api.signQuota, enabled, 0);
  const { refresh } = resource;
  const load = useCallback((force = false) => {
    if (enabled && !force && Date.now() - lastRead.current < reuseMs) return;
    lastRead.current = Date.now();
    if (!enabled) setEnabled(true);
    else void refresh(force);
  }, [enabled, refresh]);
  const applyTest = (result: SignQuotaResult) => {
    lastRead.current = Date.now();
    resource.replace(() => ({ configured: true, ...result }));
  };
  return { data: resource.data, error: resource.error, loading: resource.loading, load, applyTest };
}
export type QuotaResource = ReturnType<typeof useSignQuota>;

const failures: Record<string, string> = {
  QUOTA_TIMEOUT: '请求超时，请检查网络后重试',
  QUOTA_NETWORK_ERROR: '无法连接 Tong.sign，请检查服务地址和网络',
  QUOTA_UNAUTHORIZED: '签名服务拒绝认证，请检查密钥是否有效',
  QUOTA_INVALID_RESPONSE: 'Tong.sign 返回的额度数据无效',
  QUOTA_REQUEST_FAILED: 'Tong.sign 未能处理额度请求，请稍后重试',
};

export function quotaText({ quota, quotaError }: SignQuotaResult) {
  if (quota?.kind === 'shared') return '共享令牌：不限额';
  if (quota?.kind === 'personal') {
    if (quota.any_account) return '个人 Key：任意账号权限已开启（不限额）';
    if (quota.quota === 0) return '个人 Key：当前额度为 0，请先在 Tong.sign 用户页面申请额度';
    return `个人 Key：已用 ${quota.used} / 总额度 ${quota.quota}，剩余 ${quota.remaining}`;
  }
  if (quotaError === 'QUOTA_ENDPOINT_UNAVAILABLE') return '当前 Tong.sign 未提供额度查询接口，请升级服务端';
  return `额度读取失败：${failures[quotaError ?? ''] ?? '未获取到有效额度，请稍后重试'}`;
}

export function savedQuotaText(resource: QuotaResource) {
  if (resource.loading) return '正在读取额度…';
  if (resource.error) return `额度读取失败：${resource.error}`;
  return resource.data?.configured ? quotaText(resource.data) : '尚未配置签名服务';
}
