import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api } from '../src/api';
import { Debug, exampleParameters, messageParams, parseParameters } from '../src/Debug';
import { ImportState, deviceEditable } from '../src/Accounts';
import { JsonView } from '../src/ui';
import { SignHealth } from '../src/App';
import { filterLogs, type LiveData } from '../src/LogViewer';
import type { ActionDescriptor, InstanceStatus, QqLog } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '测试实例', profile: 'linux-x64-3.2.35-54395', device: { name: 'Linux', model: 'Linux', guidHex: '00', androidId: '00', qimei: '', signDeviceId: '', bound: false }, uin: 123456, nickname: '测试 QQ', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: false, error: null, hasTickets: true };
const descriptor: ActionDescriptor = { action: 'send_private_msg', description: '发送私聊消息', parameters: { user_id: 'positive int64', message: 'string' }, example: { action: 'send_private_msg', params: { user_id: 123456, message: 'hello' } }, returns: { status: 'ok|failed' } };
const live: LiveData = { epoch: 0, events: [], logs: [], status: 'live', gap: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, error: '', reloadLogs: vi.fn() };
describe('debug workflow', () => {
  it('only lists backend capabilities, prefills example params, and sends after explicit confirmation', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'catalog').mockResolvedValue([descriptor]); const call = vi.spyOn(api, 'call').mockResolvedValue({ status: 'ok', retcode: 0, data: { message_id: 22 } });
    render(<Debug instances={[instance]} live={live} />);
    await user.click(screen.getByRole('tab', { name: '接口文档' })); await user.click(await screen.findByRole('button', { name: '试一下' }));
    expect(screen.getByLabelText('参数 JSON')).toHaveValue(JSON.stringify(descriptor.example.params, null, 2)); expect(call).not.toHaveBeenCalled();
    expect(screen.queryByRole('option', { name: 'delete_msg' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '执行请求' })); expect(call).not.toHaveBeenCalled();
    const dialog = screen.getByRole('dialog'); await user.click(within(dialog).getByRole('button', { name: '确认执行' }));
    await waitFor(() => expect(call).toHaveBeenCalledExactlyOnceWith('one', 'send_private_msg', { user_id: 123456, message: 'hello' }));
  });
  it('keeps drafts across tabs and implements arrow-key tab navigation', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'catalog').mockResolvedValue([descriptor]); render(<Debug instances={[instance]} live={live} />);
    fireEvent.change(screen.getByLabelText('参数 JSON'), { target: { value: '{"draft":1}' } });
    await user.click(screen.getByRole('tab', { name: 'API 测试' })); await user.keyboard('{ArrowRight}'); expect(screen.getByRole('tab', { name: '消息构建' })).toHaveAttribute('aria-selected', 'true');
    await user.click(screen.getByRole('tab', { name: 'API 测试' })); expect(screen.getByLabelText('参数 JSON')).toHaveValue('{"draft":1}');
  });
  it('uploads an image to prepare a message without calling the send API', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'catalog').mockResolvedValue([descriptor]); const call = vi.spyOn(api, 'call'); const upload = vi.spyOn(api, 'upload').mockResolvedValue({ file: 'base64://aW1hZ2U=', size: 5, mediaType: 'image/png' });
    render(<Debug instances={[instance]} live={live} />); await user.click(screen.getByRole('tab', { name: '消息构建' })); await user.selectOptions(screen.getByLabelText('消息段 1 类型'), 'image');
    await user.upload(screen.getByLabelText('选择本地图片'), new File(['image'], 'test.png', { type: 'image/png' })); await user.click(screen.getByRole('button', { name: '上传并填入图片' }));
    await waitFor(() => expect(upload).toHaveBeenCalledOnce()); expect(screen.getByLabelText('图片地址 / 文件标识')).toHaveValue('base64://aW1hZ2U='); expect(call).not.toHaveBeenCalled();
  });
  it('validates object parameters and preserves int64 target strings', () => {
    expect(() => parseParameters('[]')).toThrow('JSON 对象'); expect(exampleParameters(descriptor)).toEqual(descriptor.example.params);
    expect(messageParams('group', '9007199254740993', [{ id: '1', type: 'reply', value: '42' }])).toEqual({ group_id: '9007199254740993', message: [{ type: 'reply', data: { id: '42' } }] });
    expect(() => messageParams('private', '0', [])).toThrow();
  });
});
describe('migration and safe display', () => {
  it('shows independent sign configuration even without any instances', () => {
    const { rerender } = render(<SignHealth status={{ configured: false, healthy: false, error: 'sign_not_configured', profiles: [] }} error="" />);
    expect(screen.getByText('配置缺失')).toBeInTheDocument();
    rerender(<SignHealth status={{ configured: true, healthy: true, error: null, hostOs: 'linux', hostArch: 'x64', profiles: [{ profile: 'linux-x64-3.2.35-54395', available: true, transport: '/api/tong/v1/contexts' }] }} error="" />);
    expect(screen.getByText('服务健康')).toBeInTheDocument(); expect(screen.getByText('可用')).toBeInTheDocument();
  });
  it('keeps a conflict preview and only overwrites an explicitly selected stopped instance', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'preview').mockResolvedValue({ previewId: 'preview', account: '12***56', profile: 'linux', deviceName: 'Linux', conditions: ['停止源实例'] });
    const importState = vi.spyOn(api, 'import').mockRejectedValueOnce(new Error('MIGRATION_INSTANCE_CONFLICT')).mockResolvedValueOnce(instance); const done = vi.fn().mockResolvedValue(undefined);
    render(<ImportState instances={[instance]} onClose={() => {}} onDone={done} />);
    await user.upload(screen.getByLabelText('登录态文件'), new File(['encrypted'], 'state.tongstate', { type: 'application/octet-stream' })); await user.type(screen.getByLabelText('文件密码'), 'long-password'); fireEvent.submit(screen.getByRole('button', { name: '预览迁移内容' }).closest('form')!);
    await user.click(await screen.findByRole('checkbox')); await user.click(screen.getByRole('button', { name: '确认导入' }));
    expect(await screen.findByText(/当前预览已保留/)).toBeInTheDocument(); expect(importState).toHaveBeenLastCalledWith('preview', '');
    await user.selectOptions(screen.getByLabelText('导入目标'), 'one'); await user.click(screen.getByRole('checkbox')); await user.click(screen.getByRole('button', { name: '确认覆盖并导入' }));
    await waitFor(() => expect(importState).toHaveBeenLastCalledWith('preview', 'one')); expect(done).toHaveBeenCalledOnce();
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
