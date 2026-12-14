import { statusError } from './api';
import { quotaText } from './signQuota';
import { Badge, Notice, timeLabel } from './ui';
import type { SignStatus } from './types';

export function SignHealth({ status, error }: { status: SignStatus | null; error: string }) {
  return <section className="panel sign-health"><div className="panel-title"><h2>签名服务</h2><Badge tone={!status || status.state === 'checking' ? 'neutral' : status.healthy ? 'good' : 'warn'}>{!status ? '正在读取' : !status.configured ? '配置缺失' : status.state === 'checking' ? '检测中' : status.healthy ? '服务健康' : '服务异常'}</Badge></div>
    <Notice kind="error">{error || (status?.error ? statusError(status.error) : null)}</Notice>
    {status?.configured && status.quota && <p role="status">{quotaText({ quota: status.quota })}</p>}
    {status && <><p className="muted">Bot 宿主：{status.hostOs || '环境未知'} / {status.hostArch || '架构未知'}；Tong.sign 宿主：{status.remoteHostOs || '未报告'} / {status.remoteHostArch || '未报告'}</p><div className="profile-health">{status.profiles.map(profile => <div key={profile.profile}><span>{profile.profile.startsWith('linux') ? 'Linux QQ · 3.2.35 (54395)' : profile.profile.startsWith('macos') ? 'Mac QQ · 7.0.3 (54395)' : profile.profile}</span><Badge tone={status.state === 'checking' ? 'neutral' : profile.available ? 'good' : 'warn'}>{status.state === 'checking' ? '检测中' : profile.available ? '可用' : '不可用'}</Badge></div>)}</div>{status.checkedAt && <p className="footnote">上次检测：{timeLabel(status.checkedAt)}</p>}{!status.configured && <a href="#settings">配置签名服务</a>}</>}
  </section>;
}
