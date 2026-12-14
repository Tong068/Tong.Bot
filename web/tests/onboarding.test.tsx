import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Login } from '../src/Auth';
import { SignForm, Settings } from '../src/Settings';
import { api, ApiError, errorText, type SignTestResult } from '../src/api';
import { passwordError, signUrlError } from '../src/FormFields';

describe('browser onboarding and settings', () => {
  it('counts Unicode codepoints and UTF-8 bytes like the backend', () => {
    expect(passwordError('密'.repeat(12))).toBe('');
    expect(passwordError('🔑'.repeat(6))).toContain('12');
    expect(passwordError('🔑'.repeat(65))).toContain('256');
    expect(signUrlError('http://localhost:8081/api/')).toBe('');
    for (const value of ['ftp://localhost', 'http://name:secret@localhost', 'http://localhost/path', 'http://localhost?token=value']) expect(signUrlError(value)).toContain('HTTP(S)');
  });
  it('cancels a signing test and ignores its late result after editing', async () => {
    const user = userEvent.setup(); let resolve!: (value: SignTestResult) => void;
    vi.spyOn(api, 'signQuota').mockResolvedValue({ configured: true, quota: null });
    const test = vi.spyOn(api, 'testSignSettings').mockImplementation(() => new Promise(done => { resolve = done; }));
    render(<SignForm value={{ url: 'http://localhost:8081', hasToken: true, configured: true, revision: 1 }} onSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '测试连接' }));
    expect(screen.getByRole('button', { name: '取消测试' })).toBeEnabled();
    await user.type(screen.getByLabelText('签名 API 地址'), '/api');
    expect(test.mock.calls[0][1]?.aborted).toBe(true);
    await act(async () => resolve({ healthy: true, profile: 'linux', profiles: [], quota: null }));
    expect(screen.queryByText('连接测试通过，当前签名服务可用。')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '测试连接' })).toBeEnabled();
  });
  it('submits administrator and signing together without a login or connection test', async () => {
    const user = userEvent.setup(); const setup = vi.spyOn(api, 'setup').mockResolvedValue({ initialized: true, username: 'operator', csrf: 'csrf' });
    const login = vi.spyOn(api, 'login'); const test = vi.spyOn(api, 'testSignSettings'); const onLogin = vi.fn();
    vi.spyOn(api, 'signSettings').mockResolvedValue({ url: '', hasToken: false, configured: false, revision: 0 });
    const save = vi.spyOn(api, 'saveSignSettings').mockResolvedValue({ url: 'http://localhost:8081', hasToken: true, configured: true, revision: 1 });
    render(<Login onLogin={onLogin} error="" initialized={false} />);
    expect(screen.getByLabelText('密码')).toHaveAttribute('autocomplete', 'new-password');
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.type(screen.getByLabelText('签名 API 地址'), 'http://localhost:8081'); await user.type(screen.getByLabelText('签名 API 密钥'), 'test-token');
    await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    await waitFor(() => expect(onLogin).toHaveBeenCalled());
    expect(setup).toHaveBeenCalledExactlyOnceWith('operator', 'test-password-long');
    expect(save).toHaveBeenCalledExactlyOnceWith({ url: 'http://localhost:8081', token: 'test-token', revision: 0 });
    expect(login).not.toHaveBeenCalled(); expect(test).not.toHaveBeenCalled();
  });
  it('retries only signing after the administrator has been created', async () => {
    const user = userEvent.setup(); const setup = vi.spyOn(api, 'setup').mockResolvedValue({ initialized: true, username: 'operator', csrf: 'csrf' });
    vi.spyOn(api, 'signSettings').mockResolvedValue({ url: '', hasToken: false, configured: false, revision: 0 });
    const save = vi.spyOn(api, 'saveSignSettings').mockRejectedValueOnce(new Error('保存失败')).mockResolvedValue({ url: 'http://localhost:8081', hasToken: true, configured: true, revision: 1 });
    const onLogin = vi.fn(); render(<Login onLogin={onLogin} error="" initialized={false} />);
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.type(screen.getByLabelText('签名 API 地址'), 'http://localhost:8081'); await user.type(screen.getByLabelText('签名 API 密钥'), 'test-token');
    await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('保存失败'); expect(screen.getByText(/管理员已保存/)).toBeInTheDocument();
    expect(screen.getByLabelText('签名 API 密钥')).toHaveValue('test-token');
    await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    await waitFor(() => expect(onLogin).toHaveBeenCalled()); expect(setup).toHaveBeenCalledOnce(); expect(save).toHaveBeenCalledTimes(2);
  });
  it('allows skipping signing and never fetches signing settings', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'setup').mockResolvedValue({ initialized: true, username: 'operator', csrf: 'csrf' });
    const settings = vi.spyOn(api, 'signSettings'); const onLogin = vi.fn();
    render(<Login onLogin={onLogin} error="" initialized={false} />);
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.click(screen.getByLabelText('稍后配置签名')); await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    await waitFor(() => expect(onLogin).toHaveBeenCalled()); expect(settings).not.toHaveBeenCalled();
  });
  it('accepts only one setup while a double click is still waiting', async () => {
    const user = userEvent.setup(); let finish!: (value: { initialized: boolean; username: string; csrf: string }) => void;
    const setup = vi.spyOn(api, 'setup').mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const onLogin = vi.fn(); render(<Login onLogin={onLogin} error="" initialized={false} />);
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.click(screen.getByLabelText('稍后配置签名'));
    await user.dblClick(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    expect(setup).toHaveBeenCalledOnce(); expect(screen.getByRole('button', { name: '正在创建管理员…' })).toBeDisabled();
    await act(async () => finish({ initialized: true, username: 'operator', csrf: 'csrf' }));
    expect(onLogin).toHaveBeenCalledOnce();
  });
  it('recovers a lost setup response from the current session without creating again', async () => {
    const user = userEvent.setup(); const setup = vi.spyOn(api, 'setup').mockRejectedValue(new TypeError('network'));
    vi.spyOn(api, 'session').mockResolvedValue({ initialized: true, authenticated: true, username: 'operator', csrf: 'recovered' });
    const onLogin = vi.fn(); render(<Login onLogin={onLogin} error="" initialized={false} />);
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.click(screen.getByLabelText('稍后配置签名')); await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    await waitFor(() => expect(onLogin).toHaveBeenCalledWith({ username: 'operator', csrf: 'recovered' })); expect(setup).toHaveBeenCalledOnce();
  });
  it('returns to login when another browser already initialized the installation', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'setup').mockRejectedValue(new ApiError(409, 'ADMIN_ALREADY_INITIALIZED'));
    vi.spyOn(api, 'session').mockResolvedValue({ initialized: true, authenticated: false });
    render(<Login onLogin={vi.fn()} error="" initialized={false} />);
    await user.type(screen.getByLabelText('管理员账号'), 'operator'); await user.type(screen.getByLabelText('密码'), 'test-password-long');
    await user.click(screen.getByLabelText('稍后配置签名')); await user.click(screen.getByRole('button', { name: '完成设置并进入控制台' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('管理员已创建'); expect(screen.getByRole('button', { name: '登录' })).toBeInTheDocument();
  });
  it('tests without saving, requires a token for a new host, and clears it after save', async () => {
    const user = userEvent.setup(); const value = { url: 'http://127.0.0.1:8081', hasToken: true, configured: true, revision: 2 };
    vi.spyOn(api, 'signQuota').mockResolvedValue({ configured: true, quota: null });
    const save = vi.spyOn(api, 'saveSignSettings').mockResolvedValue({ ...value, revision: 3 }); const test = vi.spyOn(api, 'testSignSettings').mockResolvedValue({ healthy: true, profile: 'linux', profiles: [], quota: null });
    const onSaved = vi.fn(); render(<SignForm value={value} onSaved={onSaved} />);
    expect(screen.queryByRole('radio')).not.toBeInTheDocument();
    expect(screen.getByLabelText('签名 API 密钥')).toHaveAttribute('minlength', '4');
    await user.click(screen.getByRole('button', { name: '测试连接' }));
    await waitFor(() => expect(test).toHaveBeenCalledExactlyOnceWith({ url: value.url, token: undefined, revision: 2 }, expect.any(AbortSignal))); expect(save).not.toHaveBeenCalled();
    await user.clear(screen.getByLabelText('签名 API 地址')); await user.type(screen.getByLabelText('签名 API 地址'), 'http://127.0.0.1:8082');
    expect(screen.getByLabelText('签名 API 密钥')).toBeRequired();
    await user.type(screen.getByLabelText('签名 API 密钥'), 'test-token'); await user.click(screen.getByRole('button', { name: '保存签名配置' }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled()); expect(screen.getByLabelText('签名 API 密钥')).toHaveValue('');
  });
  it('changes the password explicitly and ends the session on success', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'signSettings').mockResolvedValue({ url: '', hasToken: false, configured: false, revision: 0 });
    const change = vi.spyOn(api, 'changePassword').mockResolvedValue(); const ended = vi.fn();
    render(<Settings username="operator" onPasswordChanged={ended} onSignSaved={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '账号安全' }));
    await user.type(screen.getByLabelText('当前密码'), 'old-password-long'); await user.type(screen.getByLabelText('新密码'), 'new-password-long');
    await user.click(screen.getByRole('button', { name: '修改密码并重新登录' }));
    await waitFor(() => expect(change).toHaveBeenCalledExactlyOnceWith('old-password-long', 'new-password-long')); expect(ended).toHaveBeenCalledOnce();
  });
  it('explains signing conflicts instead of a generic HTTP error', () => {
    expect(errorText(new ApiError(409, 'SIGN_REVISION_CONFLICT', 'SIGN_REVISION_CONFLICT'))).toContain('重新读取');
  });
});
