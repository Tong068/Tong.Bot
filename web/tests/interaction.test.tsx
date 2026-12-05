import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api } from '../src/api';
import { ImportState, deviceEditable } from '../src/Accounts';
import { JsonView } from '../src/ui';
import { SignHealth } from '../src/App';
import { filterLogs, type LiveData } from '../src/LogViewer';
import type { InstanceStatus, QqLog } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '测试实例', profile: 'linux-x64-3.2.35-54395', device: { name: 'Linux', model: 'Linux', guidHex: '00', androidId: '00', qimei: '', signDeviceId: '', bound: false }, uin: 123456, nickname: '测试 QQ', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: false, error: null, hasTickets: true };
const live: LiveData = { epoch: 0, events: [], logs: [], status: 'live', gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '', reloadLogs: vi.fn() };
describe('migration and safe display', () => {
  it('shows independent sign configuration even without any instances', () => {
    const { rerender } = render(<SignHealth status={{ configured: false, healthy: false, error: 'sign_not_configured', profiles: [] }} error="" />);
    expect(screen.getByText('配置缺失')).toBeInTheDocument();
    rerender(<SignHealth status={{ configured: true, healthy: true, error: null, hostOs: 'linux', hostArch: 'x64', profiles: [{ profile: 'linux-x64-3.2.35-54395', available: true, transport: '/api/tong/v1/contexts' }] }} error="" />);
    expect(screen.getByText('服务健康')).toBeInTheDocument(); expect(screen.getByText('可用')).toBeInTheDocument();
  });
  it('imports Tong transfers as new instances and reports duplicate-account conflicts', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'preview').mockResolvedValue({ previewId: 'preview', account: '12***56', profile: 'linux', deviceName: 'Linux', conditions: ['停止源实例'] });
    const importState = vi.spyOn(api, 'import').mockRejectedValueOnce(new Error('此 QQ 账号已存在，不能重复导入。')).mockResolvedValueOnce(instance); const done = vi.fn().mockResolvedValue(undefined);
    render(<ImportState onClose={() => {}} onDone={done} />);
    await user.upload(screen.getByLabelText('登录态文件'), new File(['encrypted'], 'state.tongaccount', { type: 'application/json' })); await user.type(screen.getByLabelText('文件密码'), 'long-password'); fireEvent.submit(screen.getByRole('button', { name: '预览迁移内容' }).closest('form')!);
    expect(await screen.findByText(/源实例需保持暂停/)).toBeInTheDocument();
    await user.click(screen.getByRole('checkbox')); await user.click(screen.getByRole('button', { name: '确认导入' }));
    expect(await screen.findByText('此 QQ 账号已存在，不能重复导入。')).toBeInTheDocument(); expect(importState).toHaveBeenLastCalledWith('preview');
    expect(screen.queryByLabelText('导入目标')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '重新选文件' }));
    await user.type(screen.getByLabelText('文件密码'), 'long-password'); fireEvent.submit(screen.getByRole('button', { name: '预览迁移内容' }).closest('form')!);
    await user.click(await screen.findByRole('checkbox')); await user.click(screen.getByRole('button', { name: '确认导入' }));
    await waitFor(() => expect(importState).toHaveBeenCalledTimes(2)); expect(done).toHaveBeenCalledOnce();
  });
  it('locks bound or active device identity and renders message markup as text', () => {
    expect(deviceEditable(instance)).toBe(true); expect(deviceEditable({ ...instance, connected: true })).toBe(false); expect(deviceEditable({ ...instance, device: { ...instance.device, bound: true } })).toBe(false);
    const { container } = render(<JsonView value={{ message: '<img src=x onerror=alert(1)><script>alert(1)</script>' }} />);
    expect(container.querySelector('img')).toBeNull(); expect(container.querySelector('script')).toBeNull(); expect(container.textContent).toContain('<img src=x');
  });
  it('combines account, direction, type, and content filters', () => {
    const log = { instanceId: 'one', direction: 'out', kind: 'message', summary: 'Hello 世界', account: 123, senderName: 'alice', chatName: '开发群' } as QqLog;
    expect(filterLogs([log], 'one', 'out', 'message', '世界')).toEqual([log]); expect(filterLogs([log], '', 'in', '', '')).toEqual([]); expect(filterLogs([log], '', '', '', 'ALICE')).toHaveLength(1);
  });
});
