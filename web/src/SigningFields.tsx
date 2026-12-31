import { Fragment } from 'react';

const fields = [
  ['platform', '平台'], ['route', '签名接口'], ['action', '操作'], ['stage', '失败阶段'],
  ['diagnosticCode', '诊断分类'],
  ['httpStatus', 'HTTP 状态'], ['remoteApiCode', '远端业务码'], ['remoteCode', '远端错误名'],
  ['attempt', '第几次请求'], ['timeout', '是否超时'], ['remoteRequestId', '签名服务请求 ID'],
] as const;

// 账号诊断和日志详情只展示相同的公开字段，不展开任意附加数据。
export function SigningFields({ data }: { data: Record<string, unknown> }) {
  return <>{fields.map(([key, label]) => {
    const value = data[key];
    if (typeof value !== 'string' && typeof value !== 'number' && typeof value !== 'boolean') return null;
    if (value === '' || value === 'UNRECOGNIZED_REMOTE_ERROR') return null;
    const text = typeof value === 'boolean' ? (value ? '是' : '否') : String(value);
    return <Fragment key={key}><dt>{label}</dt><dd><code>{text}</code></dd></Fragment>;
  })}</>;
}
