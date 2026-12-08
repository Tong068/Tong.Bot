import { fireEvent, render, screen, within, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, it, expect, vi } from 'vitest';
import { Accounts } from '../src/Accounts';
import { api } from '../src/api';
import { PROFILES, type SignStatus, type InstanceStatus } from '../src/types';
const sign: SignStatus = { configured: true, healthy: true, error: null, profiles: PROFILES.map(p => ({ profile: p.value, available: true })) };
describe('QQ protocol profiles', () => {
  it('saves the selected Mac profile explicitly and explains host separation', async () => {
    const user = userEvent.setup(); const create = vi.spyOn(api, 'create').mockResolvedValue({} as InstanceStatus); const refresh = vi.fn();
    render(<Accounts instances={[]} nodes={[]} sign={sign} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '创建实例' })); const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByText(/与 Bot 所在电脑的操作系统无关/)).toBeInTheDocument();
    await user.type(dialog.getByLabelText('实例名称'), 'Mac synthetic'); await user.selectOptions(dialog.getByLabelText('协议版本'), PROFILES[1].value);
    expect(create).not.toHaveBeenCalled(); expect(dialog.getByText(/GUID 由 Tong.sign SDK/)).toBeInTheDocument();
    await user.click(dialog.getByRole('button', { name: '创建实例' }));
    await waitFor(() => expect(create).toHaveBeenCalledExactlyOnceWith('Mac synthetic', PROFILES[1].value, '')); expect(refresh).toHaveBeenCalledOnce();
  });
  it('shows unavailable Mac and never enables it from HTTP health alone', async () => {
    const user = userEvent.setup(); const create = vi.spyOn(api, 'create');
    render(<Accounts instances={[]} nodes={[]} sign={{ ...sign, profiles: [{ profile: PROFILES[0].value, available: true }, { profile: PROFILES[1].value, available: false }] }} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '创建实例' })); const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByRole('option', { name: /Mac QQ.*不可用/ })).toBeDisabled(); expect(dialog.getByText(/Mac SDK 要求 Tong.sign 运行于 Linux x64/)).toBeInTheDocument();
    fireEvent.change(dialog.getByLabelText('协议版本'), { target: { value: PROFILES[1].value } });
    expect(dialog.getByRole('button', { name: '创建实例' })).toBeDisabled(); expect(create).not.toHaveBeenCalled();
  });
  it('displays the persisted profile and locks it when editing an existing instance', async () => {
    const user = userEvent.setup();
    const instance: InstanceStatus = { id: 'mac', displayName: 'Saved Mac', profile: PROFILES[1].value, device: { name: 'Synthetic', model: 'Synthetic', guidHex: '0123456789abcdef0123456789abcdef', androidId: '', qimei: '', signDeviceId: '', bound: true }, uin: 12345678, nickname: '', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: true };
    render(<Accounts instances={[instance]} nodes={[]} sign={sign} loading={false} refresh={vi.fn()} />);
    expect(screen.getByText('Mac QQ')).toBeInTheDocument(); expect(screen.getByText('认证未就绪 · 有票据')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '配置' }));
    expect(screen.getByLabelText('协议版本')).toBeDisabled(); expect(screen.getByLabelText('协议版本')).toHaveValue(PROFILES[1].value);
    expect(within(screen.getByRole('dialog')).getByText(instance.device.guidHex)).toBeVisible();
  });
});
