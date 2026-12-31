import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Accounts } from '../src/Accounts';
import { Overview } from '../src/Overview';
import { api, ApiError } from '../src/api';
import type { InstanceStatus } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '测试实例', profile: 'linux', device: { name: 'Linux', model: 'Linux', guidHex: '', androidId: '', qimei: '', signDeviceId: '', bound: false }, uin: 0, nickname: '', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: true, error: null, hasTickets: false };
afterEach(() => vi.useRealTimers());
function imageUrls() {
  const create = vi.fn().mockReturnValue('blob:qr-image'); const revoke = vi.fn();
  vi.stubGlobal('URL', Object.assign(class extends URL {}, { createObjectURL: create, revokeObjectURL: revoke }));
  return { create, revoke };
}

describe('account login and deletion', () => {
  it('账号、登录弹窗和概览均先显示完整存储建议，再单独展示技术信息', async () => {
    const user = userEvent.setup();
    const code = 'SIGNING_HTTP_OUTCOME_UNKNOWN';
    const reason = '设置设备目录权限失败：权限不足，请检查签名服务运行用户是否为设备目录的所有者，以及挂载卷是否允许修改权限。';
    const signingRejection = { code, diagnosticCode: 'SIGNING_STORE_ERROR', reason, httpStatus: 503, remoteApiCode: 1503, remoteCode: 'STATE_IO',
      platform: 'linux', route: 'create-context', attempt: 1, remoteRequestId: 'ec42dd90-b6d3-4dbc-8786-2bb134409294',
      hint: 'private-hint', message: 'private-message', storage: { operation: 'private-operation' } };
    const failed = { ...instance, error: code, signingRejection };
    const expected = `${reason}\n签名 HTTP 操作结果尚未确认，已停止发送并保留原请求对账。\ncreate-context · HTTP 503 · 业务码 1503 · STATE_IO（${code}）`;
    const { rerender } = render(<Accounts instances={[failed]} nodes={[]} loading={false} refresh={vi.fn()} />);
    expect(screen.getByText(/设置设备目录权限失败/).textContent).toBe(expected);
    await user.click(screen.getByText('签名诊断'));
    expect(screen.getByText(signingRejection.remoteRequestId)).toBeVisible();
    expect(screen.getByText('SIGNING_STORE_ERROR', { selector: 'dd code' })).toBeVisible();
    expect(screen.getByText('linux', { selector: 'dd code' })).toBeVisible();
    expect(screen.getAllByText(/设置设备目录权限失败/)).toHaveLength(1);
    await user.click(screen.getByRole('button', { name: '二维码' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByRole('alert').textContent).toBe(expected);
    expect(document.body).not.toHaveTextContent('private-');

    const log = { time: '2026-12-07T02:00:00Z', instanceId: failed.id, account: 0, direction: 'system',
      kind: 'lifecycle', chatType: '', chatId: 0, chatName: '', senderId: 0, senderName: '',
      operation: 'sign-http', code, summary: reason, details: { diagnosticCode: 'SIGNING_STORE_ERROR' } };
    rerender(<Overview instances={[failed]} connections={[]} sign={null} signError=""
      live={{ status: 'live', error: '', gap: '', logs: [log] }} />);
    expect(screen.getByText(/设置设备目录权限失败.*HTTP 503/).textContent).toBe(expected);
    expect(screen.getByText(reason)).not.toHaveClass('truncate');
    expect(document.body).not.toHaveTextContent('private-');
  });

  it('二维码轮询先收到 409 时使用本地签名诊断，拒绝错型和超长原因', async () => {
    const user = userEvent.setup();
    const code = 'SIGNING_HTTP_OUTCOME_UNKNOWN';
    const reason = '打开设备锁文件失败：权限不足，请检查签名服务对设备目录及文件的访问权限。';
    const response = (text: unknown) => Response.json({ error: { code, message: 'private-message',
      signingRejection: { code, diagnosticCode: 'SIGNING_STORE_ERROR', reason: text, remoteCode: 'STATE_IO', httpStatus: 503, remoteApiCode: 1503,
        platform: 'linux', route: 'create-context', action: null, attempt: 1, hint: 'private-hint' } } }, { status: 409 });
    vi.stubGlobal('fetch', vi.fn().mockResolvedValueOnce(response(reason))
      .mockResolvedValueOnce(response('private-text'.repeat(8192))).mockResolvedValueOnce(response({ text: 'private-text' })));
    render(<Accounts instances={[{ ...instance, connected: true, state: 'fetching-qr' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    for (const expected of [reason, '操作结果尚未确认', '操作结果尚未确认']) {
      await user.click(screen.getByRole('button', { name: '二维码' }));
      const dialog = within(screen.getByRole('dialog'));
      const alert = await dialog.findByRole('alert');
      expect(alert).toHaveTextContent(expected);
      expect(alert).toHaveTextContent(code);
      expect(alert).not.toHaveTextContent('private-');
      await user.click(dialog.getByRole('button', { name: '关闭' }));
    }
  });

  it('签名拒绝显示本次操作和业务码，展开可查服务端请求 ID，不沿用已过期诊断', async () => {
    const user = userEvent.setup();
    const code = 'SIGNING_REMOTE_REJECTED';
    const signingRejection = { code, reason: '签名核心拒绝了请求，具体原因未识别', httpStatus: 409,
      remoteApiCode: 2409, remoteCode: 'UNRECOGNIZED_REMOTE_ERROR', platform: 'macos', action: 'next',
      route: 'context-action', attempt: 1, remoteRequestId: 'ec42dd90-b6d3-4dbc-8786-2bb134409294' };
    const failed = { ...instance, error: code, signingRejection };
    const props = { nodes: [], loading: false, refresh: vi.fn() };
    const { rerender } = render(<Accounts {...props} instances={[failed]} />);
    expect(screen.getByText(/签名核心拒绝了请求.*next.*HTTP 409.*业务码 2409/)).toBeInTheDocument();
    await user.click(screen.getByText('签名诊断'));
    expect(screen.getByText(signingRejection.remoteRequestId)).toBeVisible();
    expect(screen.getByText('macos')).toBeVisible();
    expect(screen.queryByText(/UNRECOGNIZED_REMOTE_ERROR/)).not.toBeInTheDocument();
    expect(screen.getByRole('link', { name: '查看此账号的日志' })).toHaveAttribute('href', '#logs?account=one');
    rerender(<Accounts {...props} instances={[{ ...failed, error: 'SIGNING_UNAUTHORIZED' }]} />);
    expect(screen.queryByText('签名诊断')).not.toBeInTheDocument();
    expect(screen.queryByText(/2409/)).not.toBeInTheDocument();
  });

  it.each([false, true])('扫码未完成时可直接获取新二维码，不先发停止请求（已有票据：%s）', async hasTickets => {
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockImplementation(() => new Promise(() => {}));
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-scan', hasTickets }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    expect(command).not.toHaveBeenCalled();
    const dialog = within(screen.getByRole('dialog'));
    await act(async () => fireEvent.click(dialog.getByRole('button', { name: hasTickets ? '重新扫码登录' : '重新获取二维码' })));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', hasTickets ? 'renew-qr' : 'start');
    expect(qr.mock.calls[0][1]?.aborted).toBe(true);
  });

  it('等待验证时可以提交新的密码登录，不读取旧验证，也不复用离线 Mac 实例', async () => {
    const user = userEvent.setup();
    const login = vi.spyOn(api, 'passwordLogin').mockResolvedValue(undefined);
    const verification = vi.spyOn(api, 'verification').mockResolvedValue({ challenge: null });
    const mac = { ...instance, id: 'old', displayName: '旧实例', profile: 'macos-test', uin: 12345678, hasTickets: true };
    const linux = { ...instance, connected: true, state: 'waiting-for-sms' };
    render(<Accounts instances={[mac, linux]} nodes={[]} loading={false} refresh={vi.fn()} />);
    const row = within(screen.getByRole('row', { name: /测试实例/ }));
    expect(row.getByRole('button', { name: '继续验证' })).toBeEnabled();
    await user.click(row.getByRole('button', { name: '密码登录' }));
    const dialog = within(screen.getByRole('dialog'));
    await user.type(dialog.getByPlaceholderText('输入要登录的 QQ 号'), '12345678');
    await user.type(dialog.getByLabelText('QQ 密码'), 'test-only');
    expect(verification).not.toHaveBeenCalled();
    expect(login).not.toHaveBeenCalled();
    await user.click(dialog.getByRole('button', { name: '登录 QQ' }));
    expect(login).toHaveBeenCalledExactlyOnceWith('one', '12345678', 'test-only');
  });

  it('重连时允许重新登录，上线后不再提供替换操作', async () => {
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    const retrying = { ...instance, connected: true, state: 'reconnecting', hasTickets: true };
    const { rerender } = render(<Accounts instances={[retrying]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: '重新登录' })));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'start');
    rerender(<Accounts instances={[{ ...retrying, online: true, state: 'online-verified' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    expect(screen.getByRole('button', { name: '启动 / 登录' })).toBeDisabled();
    expect(screen.queryByRole('button', { name: /密码登录|重新扫码登录/ })).not.toBeInTheDocument();
  });

  it('keeps the bound QQ number and clears the password on failed submission', async () => {
    const user = userEvent.setup();
    const login = vi.spyOn(api, 'passwordLogin').mockRejectedValue(new ApiError(422, 'LOGIN_PASSWORD_INVALID', 'LOGIN_PASSWORD_INVALID'));
    render(<Accounts instances={[{ ...instance, uin: 12345678, hasTickets: true }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '密码登录' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByLabelText('QQ 号')).toHaveAttribute('readonly');
    expect(dialog.getByLabelText('QQ 号')).toHaveValue('12345678');
    const password = dialog.getByLabelText('QQ 密码');
    expect(password).toHaveAttribute('type', 'password');
    await user.type(password, 'test-only');
    await user.click(dialog.getByRole('button', { name: '显示QQ 密码' }));
    expect(password).toHaveAttribute('type', 'text');
    await user.click(dialog.getByRole('button', { name: '登录 QQ' }));
    expect(login).toHaveBeenCalledExactlyOnceWith('one', '12345678', 'test-only');
    expect(dialog.getByLabelText('QQ 密码')).toHaveValue('');
    expect(dialog.getByLabelText('QQ 密码')).toHaveAttribute('type', 'password');
    expect(dialog.getByRole('alert')).toHaveTextContent('QQ 号或密码错误');
  });

  it('accepts only a successful result from the current sandboxed captcha', async () => {
    const user = userEvent.setup();
    const challenge = { id: 'current', kind: 'captcha' as const, expiresAt: Date.now() + 180000, uin: 12345678, url: 'https://t.captcha.qq.com/example?sid=sample' };
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-captcha' }]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    const previous = (await screen.findByTitle('腾讯人机验证码') as HTMLIFrameElement).contentWindow;
    await user.click(screen.getByRole('button', { name: '刷新验证码' }));
    const frame = screen.getByTitle('腾讯人机验证码') as HTMLIFrameElement;
    expect(frame).toHaveAttribute('sandbox', 'allow-scripts allow-same-origin');
    expect(frame).not.toHaveAttribute('srcdoc');
    expect(frame.src).toMatch(/^data:text\/html;charset=utf-8,/);
    expect(decodeURIComponent(frame.src)).not.toContain('sid=sample');
    const result = (source: Window | null, origin = 'null', ticket = 'test-ticket') => {
      window.dispatchEvent(new MessageEvent('message', { source, origin, data: { type: 'tong-captcha-result', ticket, randstr: 'sample' } }));
    };
    act(() => {
      result(previous);
      result(window);
      result(frame.contentWindow, 'https://example.invalid');
      result(frame.contentWindow, 'null', 'terror_invalid');
    });
    expect(verify).not.toHaveBeenCalled();
    await act(async () => { result(frame.contentWindow); result(frame.contentWindow); });
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'current', { kind: 'captcha', ticket: 'test-ticket', randstr: 'sample' });
    expect(refresh).toHaveBeenCalledOnce();
    expect(screen.queryByTitle('腾讯人机验证码')).not.toBeInTheDocument();
  });

  it.each(['/verify', '/safe/scanresult'])('restores the QQ new-device QR for %s and waits for the server result', async path => {
    const user = userEvent.setup();
    const url = `https://accounts.qq.com${path}?str_url=one%2Ftwo%2Bthree%3D%3D&from=qq`;
    vi.spyOn(api, 'verification')
      .mockResolvedValueOnce({ challenge: { id: 'choice', kind: 'device_choice', sms: true, expiresAt: Date.now() + 60000 } })
      .mockResolvedValue({ challenge: { id: 'device-qr', kind: 'device', url, expiresAt: Date.now() + 60000 } });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-device-choice' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    await user.click(await dialog.findByRole('button', { name: /手机 QQ 扫码确认/ }));
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'choice', { kind: 'device' });
    const qr = await dialog.findByRole('img', { name: '手机 QQ 新设备验证二维码' });
    expect(qr.tagName).toBe('svg');
    expect(qr.querySelector('path[fill="#000000"]')).toBeInTheDocument();
    expect(dialog.queryByRole('link')).not.toBeInTheDocument();
    expect(dialog.queryByRole('button', { name: /已完成|继续登录|安全验证/ })).not.toBeInTheDocument();
    expect(dialog.getByText(/系统会等待 QQ 返回确认结果/)).toBeInTheDocument();
  });

  it.each([
    'https://evil.qq.com/verify?str_url=test',
    'https://accounts.qq.com/safe/verify?str_url=test',
    'https://accounts.qq.com/safe/scanresult/other?str_url=test',
    'https://accounts.qq.com/safe/scanresult?str_url=one&str_url=two',
    'https://accounts.qq.com/safe/scanresult?str_url=test#fragment',
    'https://evil.qq.com/safe/scanresult?str_url=test',
    'https://accounts.qq.com/verify?str_url=one&str_url=two',
    'https://accounts.qq.com/verify?str_url=',
  ])('rejects unsafe new-device QR input %s', async url => {
    vi.spyOn(api, 'verification').mockResolvedValue({ challenge: {
      id: 'device-qr', kind: 'device', url, expiresAt: Date.now() + 60000,
    } });
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-device' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(await dialog.findByRole('alert')).toHaveTextContent('QQ 返回的新设备二维码无效');
    expect(dialog.queryByRole('img')).not.toBeInTheDocument();
    expect(dialog.queryByRole('link')).not.toBeInTheDocument();
  });

  it('offers only the SMS methods returned by QQ and waits for the user', async () => {
    const user = userEvent.setup();
    const challenge = { id: 'choice', kind: 'sms_request' as const, phoneNum: '138****5678', uplink: true, receive: true, expiresAt: Date.now() + 60000 };
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-sms-request' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    expect(await screen.findByRole('button', { name: '获取短信验证码' })).toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '主动发送短信' }));
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'choice', { kind: 'request_uplink' });
  });

  it.each([
    ['get_security_sms', '获取短信验证码', 2],
    ['get_security_sms', '获取短信验证码', 4],
    ['query_verify_method', '查询新设备验证方式', 4],
    ['check_verify_type', '确认短信验证方式', 4],
  ] as const)('shows QQ rejection during %s and only allows ending the attempt', async (stage, label, remoteCode) => {
    const user = userEvent.setup();
    const challenge = { id: 'issue', kind: 'sms_issue', stage, method: 'receive',
      remoteCode, message: '请在手机 QQ 查看安全提示。', expiresAt: Date.now() + 60000 } as const;
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-sms-action' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(await dialog.findByText(challenge.message)).toBeInTheDocument();
    expect(dialog.getByText(remoteCode === 4 ? 'QQ 已中断本次短信验证。' : 'QQ 要求进一步验证身份。')).toBeInTheDocument();
    expect(dialog.getByText(`${label}（QQ 返回码 ${remoteCode}）`)).toBeInTheDocument();
    expect(dialog.queryByRole('img')).not.toBeInTheDocument();
    expect(dialog.queryByRole('link')).not.toBeInTheDocument();
    expect(dialog.queryByRole('button', { name: /重试|获取|已完成/ })).not.toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
    expect(dialog.queryByRole('button', { name: /扫码|手机 QQ/ })).not.toBeInTheDocument();
    await user.click(dialog.getByRole('button', { name: '返回密码登录' }));
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'issue', { kind: 'dismiss_sms' });
    expect(dialog.queryByText(challenge.message)).not.toBeInTheDocument();
  });

  it('retries an explicitly retryable SMS request only after cooldown and a click', async () => {
    vi.useFakeTimers();
    const challenge = { id: 'retry', kind: 'sms_issue', stage: 'get_security_sms', method: 'uplink',
      remoteCode: 3, retryAt: Date.now() + 2000, expiresAt: Date.now() + 60000 } as const;
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-sms-action' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '继续验证' })); });
    expect(screen.getByRole('button', { name: '2 秒后重试' })).toBeDisabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(verify).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '重新获取短信内容' })); });
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'retry', { kind: 'retry_sms' });
  });

  it('requires the user to re-enter their QQ number for an explicit UIN challenge', async () => {
    const user = userEvent.setup();
    const challenge = { id: 'check-uin', kind: 'verify_uin' as const, expiresAt: Date.now() + 60000 };
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-verify-uin' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    const input = await dialog.findByLabelText('QQ 号');
    expect(input).toHaveValue('');
    expect(dialog.queryByRole('link')).not.toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
    await user.type(input, '12345678');
    await user.click(dialog.getByRole('button', { name: '核对并查看短信' }));
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'check-uin', { kind: 'verify_uin', uin: '12345678' });
  });

  it.each([['123?body=bad', '0007'], ['12345', '0\u202e012'], ['12345', ''], ['12345', '1'.repeat(4097)]])('hides malformed uplink instructions %#', async (sendTo, sms) => {
    const challenge = { id: 'bad', kind: 'uplink_sms' as const, phoneNum: null, retryAt: 0, sendTo, sms, expiresAt: Date.now() + 60000 };
    vi.spyOn(api, 'verification').mockResolvedValue({ challenge });
    const verify = vi.spyOn(api, 'verify');
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-uplink-sms' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(await dialog.findByRole('alert')).toHaveTextContent('QQ 返回的短信信息不完整');
    expect(dialog.queryByRole('link')).not.toBeInTheDocument();
    expect(dialog.queryByRole('button', { name: /复制|已发送/ })).not.toBeInTheDocument();
    expect(dialog.getByRole('button', { name: '取消登录' })).toBeEnabled();
    expect(dialog.queryByRole('button', { name: /扫码|手机 QQ/ })).not.toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
  });

  it('copies exact uplink instructions, opens a draft and checks only on explicit confirmation', async () => {
    const user = userEvent.setup();
    const challenge = { id: 'uplink-1', kind: 'uplink_sms' as const, phoneNum: '138****5678',
      sendTo: '00123456', sms: '0012 A+B &测', retryAt: 0, expiresAt: Date.now() + 60000 };
    vi.spyOn(api, 'verification').mockResolvedValueOnce({ challenge }).mockResolvedValue({ challenge: null });
    const verify = vi.spyOn(api, 'verify').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-uplink-sms' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(await dialog.findByText('138****5678')).toBeInTheDocument();
    expect(dialog.getByText(challenge.sms)).toBeInTheDocument();
    expect(dialog.getByText(challenge.sendTo)).toBeInTheDocument();
    expect(dialog.queryByRole('img')).not.toBeInTheDocument();
    expect(dialog.queryByRole('textbox')).not.toBeInTheDocument();
    expect(dialog.getByRole('link', { name: '打开短信应用' })).toHaveAttribute('href', `sms:${challenge.sendTo}?body=${encodeURIComponent(challenge.sms)}`);
    await user.click(dialog.getByRole('button', { name: '复制号码' }));
    expect(await navigator.clipboard.readText()).toBe(challenge.sendTo);
    await user.click(dialog.getByRole('button', { name: '复制内容' }));
    expect(await navigator.clipboard.readText()).toBe(challenge.sms);
    expect(verify).not.toHaveBeenCalled();
    await user.click(dialog.getByRole('button', { name: '已发送短信，点击验证' }));
    expect(verify).toHaveBeenCalledExactlyOnceWith('one', 'uplink-1', { kind: 'check_uplink' });
    expect(dialog.queryByText(challenge.sms)).not.toBeInTheDocument();
  });

  it('does not poll for uplink success and removes the SMS at the original expiry', async () => {
    vi.useFakeTimers();
    const challenge = { id: 'retry', kind: 'uplink_sms' as const, phoneNum: null,
      sendTo: '00123', sms: '0007', retryAt: Date.now() + 2000, expiresAt: Date.now() + 3500 };
    vi.spyOn(api, 'verification').mockResolvedValue({ challenge });
    const verify = vi.spyOn(api, 'verify');
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-uplink-sms' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '继续验证' })); });
    expect(screen.getByRole('button', { name: '2 秒后再次检查' })).toBeDisabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(screen.getByRole('button', { name: '再次检查' })).toBeEnabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(screen.queryByText(challenge.sms)).not.toBeInTheDocument();
    expect(screen.getByText('验证已过期，请重新登录。')).toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
  });

  it.each(['linux-x64-3.2.35-54395', 'macos-x64-7.0.3-54395'])('only offers SMS for the current %s challenge and removes it at expiry', async profile => {
    vi.useFakeTimers();
    vi.spyOn(api, 'verification').mockResolvedValue({ challenge: { id: 'sms-1', kind: 'sms_request', receive: true, uplink: true, phoneNum: null, expiresAt: Date.now() + 1500 } });
    const verify = vi.spyOn(api, 'verify');
    render(<Accounts instances={[{ ...instance, profile, connected: true, state: 'waiting-for-sms-request' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '继续验证' })); });
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByRole('button', { name: '主动发送短信' })).toBeEnabled();
    expect(dialog.getByRole('button', { name: '获取短信验证码' })).toBeEnabled();
    expect(dialog.queryByRole('button', { name: /扫码|手机 QQ/ })).not.toBeInTheDocument();
    expect(dialog.queryByRole('img')).not.toBeInTheDocument();
    await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
    expect(dialog.queryByRole('button', { name: '获取短信验证码' })).not.toBeInTheDocument();
    expect(dialog.getByText('验证已过期，请重新登录。')).toBeInTheDocument();
    expect(verify).not.toHaveBeenCalled();
  });

  it('distinguishes a new device system error from an invalid password or SMS code', async () => {
    const user = userEvent.setup();
    render(<Accounts instances={[{ ...instance, error: 'LOGIN_NEW_DEVICE_SYSTEM_FAILED' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '密码登录' }));
    const dialog = within(screen.getByRole('dialog'));
    const alert = dialog.getByRole('alert');
    expect(alert).toHaveTextContent('新设备登录阶段返回系统错误（140022002）');
    expect(alert).not.toHaveTextContent(/密码错误|短信验证码错误/);
    expect(dialog.getByRole('button', { name: '改用扫码登录' })).toBeEnabled();
  });

  it.each([
    ['LOGIN_SSO_ENCRYPTION_INVALID', '加密方式异常'],
    ['LOGIN_HEADER_ACCOUNT_MISMATCH', '响应头中的账号与本次登录的 QQ 号不一致'],
    ['LOGIN_RESULT_ACCOUNT_MISSING', '缺少有效的 QQ 号'],
    ['LOGIN_RESULT_ACCOUNT_MISMATCH', '登录结果中的账号与本次登录的 QQ 号不一致'],
  ])('does not report a locally bound account for %s on a pending instance', async (error, message) => {
    render(<Accounts instances={[{ ...instance, pendingLogin: true, uin: 0, hasTickets: false, error }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '密码登录' }));
    const alert = within(screen.getByRole('dialog')).getByRole('alert');
    expect(alert).toHaveTextContent(message);
    expect(alert).not.toHaveTextContent('此实例绑定');
  });

  it.each([false, true])('offers QR login when QQ rejects the SMS credential (saved tickets %s)', async hasTickets => {
    const user = userEvent.setup();
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, hasTickets, error: 'LOGIN_COOKIE_INVALID' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '密码登录' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByRole('alert')).toHaveTextContent('QQ 未接受本次验证凭据');
    await user.click(dialog.getByRole('button', { name: '改用扫码登录' }));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', hasTickets ? 'renew-qr' : 'start');
  });

  it.each(['https://qq.com.example.invalid/?sid=1', 'http://t.captcha.qq.com/?sid=2', 'https://t.captcha.qq.com/'])('blocks invalid verification links %s', async url => {
    const user = userEvent.setup();
    vi.spyOn(api, 'verification').mockResolvedValue({ challenge: { kind: 'captcha', id: 'invalid', uin: 12345678, url, expiresAt: Date.now() + 60000 } });
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-captcha' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('无法识别腾讯验证链接');
    expect(screen.queryByTitle('腾讯人机验证码')).not.toBeInTheDocument();
  });

  it('stops the selected instance and discards a late verification fetch when cancelled', async () => {
    const user = userEvent.setup();
    const read = vi.spyOn(api, 'verification').mockImplementation(() => new Promise(() => {}));
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, connected: true, state: 'waiting-for-sms' }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '继续验证' }));
    await user.click(screen.getByRole('button', { name: '取消登录' }));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'stop');
    expect(read.mock.calls[0][1]?.aborted).toBe(true);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it.each([null, "SIGNING_SERVER_DISCONNECTED", "REGISTER_REJECTED"])("retries unfinished first login with fresh QR instead of restoring failed tickets (%s)", async error => {
    const user = userEvent.setup();
    const command = vi.spyOn(api, "command").mockResolvedValue(undefined);
    const create = vi.spyOn(api, "create");
    const remove = vi.spyOn(api, "deleteInstance");
    const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, pendingLogin: true, hasTickets: true, device: { ...instance.device, bound: true }, error }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.queryByRole("button", { name: "启动 / 登录" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "二维码" }));
    const dialog = within(screen.getByRole("dialog"));
    expect(screen.getByRole("dialog")).toHaveTextContent("无需创建新实例");
    expect(screen.getByRole("dialog")).not.toHaveTextContent("无需重新获取二维码");
    await user.click(dialog.getByRole("button", { name: "重新扫码登录" }));
    expect(command).toHaveBeenCalledExactlyOnceWith("one", "renew-qr");
    expect(create).not.toHaveBeenCalled();
    expect(remove).not.toHaveBeenCalled();
  });
  it('saves debug only for the selected online account without restarting either account', async () => {
    const user = userEvent.setup();
    const update = vi.spyOn(api, 'update').mockResolvedValue({ ...instance, packetDebug: true });
    const command = vi.spyOn(api, 'command');
    const refresh = vi.fn().mockResolvedValue(undefined);
    const first = { ...instance, online: true, connected: true, state: 'online', packetDebug: false };
    const second = { ...first, id: 'two', displayName: '正常账号' };
    const { rerender } = render(<Accounts instances={[first, second]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(within(screen.getByRole('row', { name: /测试实例/ })).getByRole('button', { name: '配置' }));
    const checkbox = screen.getByRole('checkbox', { name: 'Debug：记录此账号完整收发包' });
    expect(checkbox).not.toBeChecked(); expect(checkbox).toBeEnabled();
    expect(screen.getByRole('checkbox', { name: '群消息 sender 优先使用缓存' })).toBeChecked();
    expect(screen.getByRole('dialog')).toHaveTextContent('补全 sender.role 后再推送');
    expect(screen.getByRole('dialog')).toHaveTextContent('不猜测角色');
    checkbox.focus(); await user.keyboard(' ');
    expect(checkbox).toBeChecked(); expect(update).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '保存配置' }));
    await waitFor(() => expect(refresh).toHaveBeenCalledOnce());
    expect(update).toHaveBeenCalledExactlyOnceWith('one', { displayName: '测试实例', packetDebug: true, rosterCache: true });
    expect(command).not.toHaveBeenCalled();
    rerender(<Accounts instances={[{ ...first, packetDebug: true, packetDebugStatus: { enabled: true, recording: true, error: null, packets: 2, bytes: 40, directory: '/data/.private/accounts/one/packet-debug' } }, second]} nodes={[]} loading={false} refresh={refresh} />);
    expect(within(screen.getByRole('row', { name: /测试实例/ })).getByText('Debug 记录中')).toBeInTheDocument();
    expect(within(screen.getByRole('row', { name: /正常账号/ })).queryByText(/Debug/)).not.toBeInTheDocument();
    await user.click(within(screen.getByRole('row', { name: /测试实例/ })).getByRole('button', { name: '配置' }));
    expect(screen.getByRole('checkbox', { name: /Debug/ })).toBeChecked();
    expect(screen.getByText('/data/.private/accounts/one/packet-debug')).toBeInTheDocument();
    await user.click(screen.getByRole('checkbox', { name: /Debug/ }));
    await user.click(screen.getByRole('button', { name: '保存配置' }));
    await waitFor(() => expect(update).toHaveBeenLastCalledWith('one', { displayName: '测试实例', packetDebug: false, rosterCache: true }));
  });
  it('shows a capture failure independently and retains configuration when saving fails', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'update').mockRejectedValue(new Error('PACKET_DEBUG_IO'));
    const refresh = vi.fn();
    render(<Accounts instances={[{ ...instance, packetDebug: true, packetDebugStatus: { enabled: true, recording: false, error: 'PACKET_DEBUG_IO', packets: 4, bytes: 60, directory: '/private/packets' } }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.getByText('Debug 记录异常')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '配置' }));
    expect(screen.getByRole('alert')).toHaveTextContent('账号连接不受影响');
    await user.click(screen.getByRole('button', { name: '保存配置' }));
    await waitFor(() => expect(screen.getAllByRole('alert')).toHaveLength(2));
    expect(screen.getByRole('checkbox', { name: /Debug/ })).toBeChecked();
    expect(refresh).not.toHaveBeenCalled();
  });
  it.each(['SSO_AUTHENTICATION_MISMATCH', 'LOGIN_QR_REQUIRED', 'TONG_SIGN_FRESH_QR_REQUIRED'])('offers QR renewal after %s without restoring the rejected tickets', async error => {
    const user = userEvent.setup(); imageUrls();
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['renewed'], { type: 'image/png' }));
    const saved = { ...instance, hasTickets: true, uin: 12345678, error };
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<Accounts instances={[saved]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.queryByRole('button', { name: '启动 / 登录' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '二维码' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByRole('alert')).toHaveTextContent(error);
    expect(dialog.getByRole('alert')).toHaveTextContent('重新扫码登录');
    expect(screen.getByRole('dialog')).not.toHaveTextContent('无需重新获取二维码');
    await user.click(dialog.getByRole('button', { name: '重新扫码登录' }));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'renew-qr');
    expect(qr).not.toHaveBeenCalled();
    rerender(<Accounts instances={[{ ...saved, error: null, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument();
    expect(screen.getByRole('dialog')).toHaveTextContent('使用原 QQ 账号');
  });
  it.each(['QR_EXPIRED', 'QR_CANCELLED', 'SIGNING_SERVER_DISCONNECTED'])('keeps QR renewal after %s and makes it available after closing the dialog', async error => {
    const user = userEvent.setup(); imageUrls();
    const command = vi.spyOn(api, 'command').mockResolvedValue(undefined);
    vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['renewed'], { type: 'image/png' }));
    const saved = { ...instance, hasTickets: true, uin: 12345678 };
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<Accounts instances={[{ ...saved, error: 'SSO_AUTHENTICATION_MISMATCH' }]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '重新扫码登录' }));
    rerender(<Accounts instances={[{ ...saved, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument();
    rerender(<Accounts instances={[{ ...saved, error }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '重新扫码登录' }));
    await waitFor(() => expect(command).toHaveBeenCalledTimes(2));
    await user.click(screen.getByRole('button', { name: '关闭' }));
    await user.click(screen.getByRole('button', { name: '重新扫码登录' }));
    await waitFor(() => expect(command).toHaveBeenCalledTimes(3));
    expect(command.mock.calls).toEqual([['one', 'renew-qr'], ['one', 'renew-qr'], ['one', 'renew-qr']]);
  });
  it('changes a failed restore request to explicit QR renewal while keeping ordinary startup unchanged', async () => {
    const user = userEvent.setup();
    const command = vi.spyOn(api, 'command')
      .mockRejectedValueOnce(new ApiError(409, 'SSO_AUTHENTICATION_MISMATCH', 'SSO_AUTHENTICATION_MISMATCH'))
      .mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, hasTickets: true }]} nodes={[]} loading={false} refresh={vi.fn().mockResolvedValue(undefined)} />);
    await user.click(screen.getByRole('button', { name: '启动 / 登录' }));
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'start');
    expect(within(screen.getByRole('dialog')).getByRole('alert')).toHaveTextContent('保存的登录态未通过认证');
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '重新扫码登录' }));
    expect(command.mock.calls).toEqual([['one', 'start'], ['one', 'renew-qr']]);
  });
  it('fetches a newly ready QR immediately and ignores the superseded request', async () => {
    vi.useFakeTimers(); const urls = imageUrls();
    let finish!: (blob: Blob | null) => void;
    const qr = vi.spyOn(api, 'qr').mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }))
      .mockResolvedValue(new Blob(['ready'], { type: 'image/png' }));
    const refresh = vi.fn();
    const { rerender } = render(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(qr).toHaveBeenCalledOnce();
    rerender(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    await act(async () => {});
    expect(qr).toHaveBeenCalledTimes(2); expect(qr.mock.calls[0][1]?.aborted).toBe(true);
    expect(screen.getByRole('img')).toHaveAttribute('src', 'blob:qr-image');
    await act(async () => finish(null));
    expect(screen.getByRole('img')).toBeInTheDocument(); expect(urls.create).toHaveBeenCalledOnce();
  });
  it('shows QR while an unrelated post-start refresh is still pending', async () => {
    imageUrls(); vi.spyOn(api, 'command').mockResolvedValue(undefined);
    vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['ready'], { type: 'image/png' }));
    let finish!: () => void;
    const refresh = vi.fn(() => new Promise<void>(resolve => { finish = resolve; }));
    const { rerender } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '启动 / 登录' }));
    await act(async () => {});
    rerender(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument();
    expect(screen.queryByText('正在启动账号')).not.toBeInTheDocument();
    await act(async () => finish());
  });
  it('waits for startup then polls until a PNG is ready and releases it on close', async () => {
    vi.useFakeTimers(); const urls = imageUrls();
    let started!: () => void;
    const command = vi.spyOn(api, 'command').mockImplementation(() => new Promise(resolve => { started = resolve; }));
    const qr = vi.spyOn(api, 'qr').mockResolvedValueOnce(null).mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender, unmount } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '启动 / 登录' }));
    expect(screen.getByText('正在启动账号')).toBeInTheDocument(); expect(qr).not.toHaveBeenCalled();
    await act(async () => started());
    expect(qr).not.toHaveBeenCalled();
    rerender(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    await act(async () => {});
    expect(command).toHaveBeenCalledExactlyOnceWith('one', 'start'); expect(qr).toHaveBeenCalledOnce();
    expect(screen.getByText('正在等待二维码，生成后会自动显示。')).toBeInTheDocument(); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2000));
    expect(screen.getByRole('img', { name: '测试实例 的 QQ 登录二维码' })).toHaveAttribute('src', 'blob:qr-image');
    expect(urls.create).toHaveBeenCalledOnce();
    unmount(); expect(qr.mock.calls[1][1]?.aborted).toBe(true); expect(urls.revoke).toHaveBeenCalledWith('blob:qr-image');
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledTimes(2);
  });
  it('shows the actual login failure and lets the user restart from the dialog', async () => {
    const user = userEvent.setup(); imageUrls();
    const command = vi.spyOn(api, 'command').mockRejectedValueOnce(new ApiError(422, 'CONNECTION_NOT_CONFIGURED', 'CONNECTION_NOT_CONFIGURED')).mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const refresh = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '启动 / 登录' }));
    expect(within(screen.getByRole('dialog')).getByRole('alert')).toHaveTextContent('请先在系统设置中配置签名服务');
    expect(qr).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '重新获取二维码' }));
    rerender(<Accounts instances={[{ ...instance, state: 'fetching-qr', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(await screen.findByRole('img')).toBeInTheDocument(); expect(command).toHaveBeenCalledTimes(2);
  });
  it.each(['restoring', 'authenticating', 'connecting', 'registering', 'registered-awaiting-heartbeat', 'online-verified'])('does not request QR images in %s', async state => {
    vi.useFakeTimers(); const qr = vi.spyOn(api, 'qr'); const command = vi.spyOn(api, 'command'); const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, state, connected: true, hasTickets: true, online: state === 'online-verified' }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(() => vi.advanceTimersByTimeAsync(10000));
    fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: '刷新' }));
    await act(() => vi.advanceTimersByTimeAsync(10000));
    expect(qr).not.toHaveBeenCalled(); expect(command).not.toHaveBeenCalled();
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    expect(screen.getByRole('dialog')).not.toHaveTextContent('使用手机 QQ 扫描');
  });
  it('cancels QR polling after scan confirmation and keeps it stopped after login and reopening', async () => {
    vi.useFakeTimers(); const urls = imageUrls(); const refresh = vi.fn().mockResolvedValue(undefined);
    const qr = vi.spyOn(api, 'qr').mockResolvedValue(new Blob(['png'], { type: 'image/png' }));
    const { rerender } = render(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(screen.getByRole('img')).toBeInTheDocument();
    rerender(<Accounts instances={[{ ...instance, state: 'authenticating', connected: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.getByRole('dialog')).toHaveTextContent('无需再次扫码');
    expect(qr.mock.calls[0][1]?.aborted).toBe(true); expect(urls.revoke).toHaveBeenCalledWith('blob:qr-image');
    expect(screen.queryByRole('img')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledOnce();
    rerender(<Accounts instances={[{ ...instance, state: 'online-verified', connected: true, online: true, hasTickets: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.getByRole('heading', { name: 'QQ 已登录' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '完成' })); fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledOnce();
  });
  it('stops polling terminal failures and removes stale QR images', async () => {
    vi.useFakeTimers(); imageUrls();
    const qr = vi.spyOn(api, 'qr').mockResolvedValueOnce(new Blob(['png'], { type: 'image/png' }))
      .mockRejectedValue(new ApiError(409, 'QR_EXPIRED', 'QR_EXPIRED'));
    render(<Accounts instances={[{ ...instance, state: 'waiting-for-scan', connected: true }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    fireEvent.click(screen.getByRole('button', { name: '二维码' }));
    await act(async () => {}); expect(screen.getByRole('img')).toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(2000));
    expect(screen.getByRole('alert')).toHaveTextContent('二维码已过期'); expect(screen.queryByRole('img')).not.toBeInTheDocument();
    await act(() => vi.advanceTimersByTimeAsync(10000)); expect(qr).toHaveBeenCalledTimes(2);
  });
  it.each([['SIGNING_UNAUTHORIZED', '签名服务拒绝认证'], ['SIGNING_DEVICE_BUSY', '旧 Bot 实例']])('displays asynchronous %s failures reported by account status', async (error, message) => {
    const user = userEvent.setup(); const qr = vi.spyOn(api, 'qr');
    render(<Accounts instances={[{ ...instance, error }]} nodes={[]} loading={false} refresh={vi.fn()} />);
    await user.click(screen.getByRole('button', { name: '二维码' }));
    expect(within(screen.getByRole('dialog')).getByRole('alert')).toHaveTextContent(message); expect(qr).not.toHaveBeenCalled();
  });
  it('requires confirmation, deletes suspended instances too, and refreshes the list', async () => {
    const user = userEvent.setup(); const remove = vi.spyOn(api, 'deleteInstance').mockResolvedValue(undefined);
    const command = vi.spyOn(api, 'command'); const refresh = vi.fn().mockResolvedValue(undefined);
    render(<Accounts instances={[{ ...instance, transferSuspended: true }]} nodes={[]} loading={false} refresh={refresh} />);
    expect(screen.queryByRole('button', { name: '退出 QQ' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '删除' }));
    expect(screen.getByRole('dialog')).toHaveTextContent('关联 OneBot 连接'); expect(screen.getByRole('button', { name: '取消' })).toHaveFocus(); expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '取消' })); expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '删除' }));
    await user.click(screen.getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(refresh).toHaveBeenCalledOnce()); expect(remove).toHaveBeenCalledExactlyOnceWith('one'); expect(command).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getByRole('status')).toHaveTextContent('已删除');
  });
  it('keeps the deletion dialog and account when removal fails', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'deleteInstance').mockRejectedValue(new Error('SESSION_STORE_BUSY'));
    const refresh = vi.fn(); render(<Accounts instances={[instance]} nodes={[]} loading={false} refresh={refresh} />);
    await user.click(screen.getByRole('button', { name: '删除' })); await user.click(screen.getByRole('button', { name: '确认删除' }));
    expect(screen.getByRole('dialog')).toBeInTheDocument(); expect(screen.getByRole('alert')).toHaveTextContent('实例数据正被其他进程使用'); expect(refresh).not.toHaveBeenCalled();
  });
});
