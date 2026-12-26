import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { Accounts } from '../src/Accounts';
import { api, ApiError } from '../src/api';
import type { InstanceStatus } from '../src/types';

function account(id: string, extra: Partial<InstanceStatus> = {}): InstanceStatus {
  return {
    id, displayName: `账号${id}`, nickname: '', uin: 0, profile: 'linux',
    device: { name: `Linux-${id}`, model: 'Linux', guidHex: '', androidId: '', qimei: '', signDeviceId: '', bound: false },
    state: 'stopped', online: false, connected: false, tokenReady: false, signHealthy: true, hasTickets: true, error: null,
    ...extra,
  };
}
const online = account('A', { online: true, connected: true, state: 'online-verified', uin: 111111 });
const offline = account('B');
const scanning = account('C', { state: 'waiting-for-scan', connected: true, hasTickets: false });
const suspended = account('D', { transferSuspended: true });
function mount(items: InstanceStatus[]) {
  const refresh = vi.fn().mockResolvedValue(undefined);
  const page = (instances: InstanceStatus[]) => <Accounts instances={instances} nodes={[]} loading={false} refresh={refresh} />;
  const { rerender, unmount } = render(page(items));
  return { refresh, update: (items: InstanceStatus[]) => rerender(page(items)), unmount };
}
const choose = (label: string) => fireEvent.click(screen.getByLabelText(label));
const button = (name: string) => screen.getByRole('button', { name });
const selectAll = () => choose('全选当前结果');
const submit = async (action: string) => {
  fireEvent.click(button(`${action}所选`));
  await act(async () => { fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: `确认${action}` })); });
};

describe('账号多选与批量操作', () => {
  it('按 ID 保留勾选；实时移出筛选的实例不再参与操作，改变条件会清空勾选', () => {
    const { update } = mount([online, offline, scanning]);
    fireEvent.click(screen.getByRole('button', { name: /^未在线/ }));
    selectAll();
    expect(screen.getByText('已选 2 个')).toBeInTheDocument();
    update([scanning, { ...offline, online: true }, online]);
    expect(screen.getByText('已选 1 个')).toBeInTheDocument();
    update([offline, scanning, online]);
    expect(screen.getByLabelText('选择 账号C')).toBeChecked();
    expect(screen.getByLabelText('选择 账号B')).not.toBeChecked();
    expect(screen.getByLabelText('全选当前结果')).toBePartiallyChecked();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: ' linux-B ' } });
    expect(button('删除所选')).toBeDisabled();
    selectAll();
    expect(screen.getByText('账号B')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /^待验证/ }));
    expect(screen.queryByRole('group', { name: '批量操作' })).not.toBeInTheDocument();
    fireEvent.click(button('清除筛选'));
    expect(screen.getByText('已选 0 个')).toBeInTheDocument();
  });

  it('区分本页与筛选结果全选，跨页勾选并在删除末页后回退', () => {
    const items = Array.from({ length: 21 }, (_, i) => account(String(i)));
    const { update } = mount(items);
    choose('全选本页');
    expect(screen.getByText('已选 20 个')).toBeVisible();
    fireEvent.click(screen.getByLabelText('下一页'));
    expect(screen.getByLabelText('选择 账号20')).not.toBeChecked();
    fireEvent.click(screen.getByText('全选 21 个结果'));
    expect(screen.getByText('已选 21 个')).toBeVisible();
    choose('全选本页');
    update(items.slice(0, 20));
    expect(screen.getByLabelText('全选当前结果')).toBeChecked();
    fireEvent.click(screen.getByText('清空选择'));
    expect(screen.getByLabelText('全选当前结果')).not.toBeChecked();
  });

  it('上线区分恢复与重扫，不替换扫码、验证、重连、迁移暂停或已在线账号', async () => {
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    const { refresh } = mount([online, offline, scanning, suspended,
      account('E', { error: 'LOGIN_QR_REQUIRED' }), account('F', { signConfigured: false }),
      account('G', { state: 'waiting-for-sms', connected: true }), account('H', { state: 'reconnecting' }),
      account('I', { hasTickets: false }), account('J', { uin: online.uin }),
    ]);
    selectAll();
    await submit('上线');
    expect(command.mock.calls).toEqual([['B', 'start'], ['E', 'renew-qr'], ['I', 'start']]);
    expect(refresh).toHaveBeenCalledOnce();
    expect(screen.getByRole('status')).toHaveTextContent('已提交 3 个上线请求 · 跳过 7 个');
    expect(screen.getByText('已选 0 个')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /^待验证/ }));
    expect(screen.getAllByRole('row')).toHaveLength(4);
  });

  it('重复 QQ 需手动选定一个实例，不能互相抢占', async () => {
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    mount([account('1', { uin: 123456 }), account('2', { uin: 123456 })]);
    selectAll();
    expect(button('上线所选')).toBeDisabled();
    expect(screen.getByText(/同一 QQ 请只选一个实例/)).toBeVisible();
    choose('选择 账号2');
    await submit('上线');
    expect(command).toHaveBeenCalledExactlyOnceWith('1', 'start');
  });

  it('下线只停止运行中的所选实例，不清除票据', async () => {
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    mount([online, offline, scanning, suspended, { ...online, id: 'other', displayName: '保留' }]);
    selectAll(); choose('选择 保留');
    fireEvent.click(button('下线所选'));
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('保留登录票据');
    expect(dialog).not.toHaveTextContent('账号B');
    expect(command).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(button('确认下线')); });
    expect(command.mock.calls).toEqual([['A', 'stop'], ['C', 'stop']]);
  });

  it('删除默认聚焦取消，失败保留勾选，重试只删除失败项', async () => {
    const remove = vi.spyOn(api, 'deleteInstance').mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error('SESSION_STORE_BUSY')).mockResolvedValue(undefined);
    const { refresh } = mount([online, offline, suspended]);
    choose('选择 账号A'); choose('选择 账号D');
    fireEvent.click(button('删除所选'));
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('无法撤销');
    expect(dialog).not.toHaveTextContent('账号B');
    expect(button('取消')).toHaveFocus();
    fireEvent.click(button('取消'));
    expect(remove).not.toHaveBeenCalled();
    await submit('删除');
    expect(remove.mock.calls).toEqual([['A'], ['D']]);
    expect(screen.getByRole('alert')).toHaveTextContent(/账号D.*实例数据正被其他进程使用/);
    expect(screen.getByLabelText('选择 账号A')).not.toBeChecked();
    expect(screen.getByLabelText('选择 账号D')).toBeChecked();
    await submit('删除');
    expect(remove.mock.calls).toEqual([['A'], ['D'], ['D']]);
    expect(refresh).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('限制并发，执行时锁定交互，取消剩余不会重发已完成的请求', async () => {
    let finish!: () => void;
    const block = new Promise<void>(resolve => { finish = resolve; });
    const command = vi.spyOn(api, 'command').mockReturnValue(block);
    mount(Array.from({ length: 6 }, (_, i) => account(String(i))));
    selectAll(); await submit('上线');
    expect(command).toHaveBeenCalledTimes(4);
    expect(screen.getByRole('progressbar')).toHaveAttribute('max', '6');
    expect(screen.getByLabelText('选择 账号4')).toBeDisabled();
    expect(screen.getByRole('searchbox')).toBeDisabled();
    fireEvent.click(button('取消剩余'));
    await act(async () => finish());
    expect(command).toHaveBeenCalledTimes(4);
    expect(screen.getByRole('status')).toHaveTextContent('未执行 2 个');
    expect(screen.getByText('已选 2 个')).toBeVisible();
  });

  it('排队中状态改变时不会再启动对应实例', async () => {
    let finish!: () => void;
    const block = new Promise<void>(resolve => { finish = resolve; });
    const command = vi.spyOn(api, 'command').mockReturnValue(block);
    const items = Array.from({ length: 5 }, (_, i) => account(String(i)));
    const { update } = mount(items);
    selectAll(); await submit('上线');
    update([...items.slice(0, 4), { ...scanning, id: '4' }]);
    await act(async () => finish());
    expect(command).toHaveBeenCalledTimes(4);
    expect(screen.getByRole('status')).toHaveTextContent('跳过 1 个');
  });

  it('会话失效后不再继续发出删除命令', async () => {
    const remove = vi.spyOn(api, 'deleteInstance').mockRejectedValue(new ApiError(401, 'UNAUTHORIZED'));
    mount(Array.from({ length: 5 }, (_, i) => account(String(i))));
    selectAll(); await submit('删除');
    expect(remove).toHaveBeenCalledTimes(4);
    expect(screen.getByRole('alert')).toHaveTextContent('未执行 1 个');
  });
});
