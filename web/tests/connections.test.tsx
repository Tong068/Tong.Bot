import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api, ApiError } from '../src/api';
import { ConnectionEditor, Connections } from '../src/Connections';
import { connectionAddress, connectionDefaults, createConnectionInput, validConnectionUrl, validListenHost, validateConnection } from '../src/connectionModel';
import type { ConnectionKind, ConnectionView, InstanceStatus } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '账号一', profile: 'linux-x64-3.2.35-54395', device: { name: 'Linux', model: 'Linux', guidHex: '00', androidId: '00', qimei: '', signDeviceId: '', bound: false }, uin: 123456, nickname: '测试 QQ', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: false, error: null, hasTickets: true };
const instances = [instance, { ...instance, id: 'two', displayName: '账号二' }];
const view = (overrides: Partial<ConnectionView> = {}): ConnectionView => ({ ...connectionDefaults('http_api', 'one'), id: 'c-one', name: '应用一', hasAccessToken: true, hasHttpSecret: false, revision: 1, status: { id: 'c-one', transport: 'http_api', instanceId: 'one', state: 'disabled' }, ...overrides });
function editor(original?: ConnectionView, kind: ConnectionKind = 'http_api') {
  const saved = vi.fn(); const close = vi.fn();
  render(<ConnectionEditor kind={kind} original={original} instances={instances} initialInstanceId="one" onSaved={saved} onClose={close} />);
  return { saved, close };
}
const submit = () => fireEvent.submit(screen.getByRole('button', { name: /^(创建连接|保存修改)$/ }).closest('form')!);

describe('connection contract validation', () => {
  it('formats raw or bracketed IPv6 addresses and keeps protocol-specific defaults', () => {
    expect(connectionAddress({ ...connectionDefaults('http_api'), host: '::1' })).toBe('http://[::1]:3001/');
    expect(connectionAddress({ ...connectionDefaults('forward_ws'), host: '[::]' })).toBe('ws://[::]:3002/');
    expect(connectionDefaults('forward_ws')).toMatchObject({ port: 3002, enabled: false });
    for (const host of ['127.0.0.1', '0.0.0.0', '::', '::1', '2001:db8::1']) expect(validListenHost(host)).toBe(true);
    for (const host of ['localhost', '127.1', '256.0.0.1', '127.0.0.1/path', 'fe80::1%3', '::bad::']) expect(validListenHost(host)).toBe(false);
    expect(validConnectionUrl('wss://[::1]:3001/events', 'reverse_ws')).toBe(true);
    for (const url of ['https://example.test', 'wss://user:pass@example.test', 'wss://example.test/?token=secret', 'wss://example.test/#x', 'wss://example.test/?', 'wss://example.test/\u0000']) expect(validConnectionUrl(url, 'reverse_ws')).toBe(false);
  });
  it('enforces connection bounds and token characters without token length restrictions', () => {
    const input = { ...connectionDefaults('http_api', 'one'), name: '应用', accessToken: 'a'.repeat(16) };
    expect(validateConnection(input)).toBe('');
    for (const patch of [{ name: 'x'.repeat(65) }, { port: 1023 }, { port: 65536 }, { heartbeatSeconds: 4 }, { reconnectSeconds: 301 }, { requestTimeoutSeconds: 121 }, { accessToken: '短'.repeat(16) }, { accessToken: 'with space'.repeat(3) }, { accessToken: 'a\n' }]) expect(validateConnection({ ...input, ...patch })).not.toBe('');
    expect(validateConnection({ ...input, accessToken: 'a'.repeat(4096), port: 1024, heartbeatSeconds: 5, reconnectSeconds: 300, requestTimeoutSeconds: 120 })).toBe('');
    for (const kind of ['http_api', 'forward_ws', 'reverse_ws', 'http_post'] as const) {
      for (const accessToken of [undefined, '', 'x', 'a'.repeat(4097), 'a'.repeat(65536)]) {
        expect(validateConnection({ ...input, kind, url: kind === 'reverse_ws' ? 'wss://example.test/events' : 'https://example.test/events', accessToken })).toBe('');
      }
    }
    const keep = { mode: 'keep' as const, value: '' };
    const payload = createConnectionInput(view(), keep, keep, view());
    expect(payload).not.toHaveProperty('accessToken'); expect(payload).not.toHaveProperty('httpSecret'); expect(payload).not.toHaveProperty('status'); expect(payload).not.toHaveProperty('id'); expect(payload.revision).toBe(1);
  });
});

describe('connection editor', () => {
  it('creates disabled listeners only on explicit save and validates before posting', async () => {
    const user = userEvent.setup(); const create = vi.spyOn(api, 'createConnection').mockResolvedValue(view()); const { saved } = editor();
    expect(screen.getByLabelText('监听 IP（必填）')).toHaveValue('127.0.0.1'); expect(screen.getByLabelText('监听端口（必填）')).toHaveValue(3001);
    expect(screen.getByLabelText('保存后启用连接')).not.toBeChecked(); expect(screen.getByLabelText('连接名称（必填）')).toHaveAttribute('maxlength', '64');
    const token = screen.getByLabelText('访问令牌');
    expect(token).not.toBeRequired(); expect(token).not.toHaveAttribute('minlength'); expect(token).not.toHaveAttribute('maxlength');
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '新连接' } });
    fireEvent.change(token, { target: { value: 'with space' } }); submit();
    expect(await screen.findByRole('alert')).toHaveTextContent('访问令牌'); expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '生成访问令牌' })); expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '复制新访问令牌' })); expect(create).not.toHaveBeenCalled();
    submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(create.mock.calls[0][0]).toMatchObject({ name: '新连接', kind: 'http_api', enabled: false, host: '127.0.0.1', port: 3001 });
    expect(create.mock.calls[0][0].accessToken).toMatch(/^[a-f0-9]{64}$/); expect(create.mock.calls[0][0]).not.toHaveProperty('revision');
  });
  it.each(['http_api', 'forward_ws', 'reverse_ws', 'http_post'] as const)('creates %s connections without a token', async kind => {
    const create = vi.spyOn(api, 'createConnection').mockResolvedValue(view({ kind, hasAccessToken: false })); const { saved } = editor(undefined, kind);
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '无令牌连接' } });
    if (kind === 'reverse_ws' || kind === 'http_post') fireEvent.change(screen.getByLabelText('目标 URL（必填）'), { target: { value: kind === 'reverse_ws' ? 'wss://example.test/events' : 'https://example.test/events' } });
    submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(create.mock.calls[0][0]).not.toHaveProperty('accessToken');
  });
  it.each([1, 4097])('saves a token with %i characters unchanged', async length => {
    const accessToken = 'a'.repeat(length);
    const create = vi.spyOn(api, 'createConnection').mockResolvedValue(view()); const { saved } = editor();
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '自定义令牌连接' } });
    fireEvent.change(screen.getByLabelText('访问令牌'), { target: { value: accessToken } });
    submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(create.mock.calls[0][0].accessToken).toBe(accessToken);
  });
  it('preserves existing secrets by omission and keeps kind immutable', async () => {
    const update = vi.spyOn(api, 'updateConnection').mockResolvedValue(view({ revision: 2 })); const { saved } = editor(view());
    expect(screen.getByLabelText('访问令牌')).toHaveValue(''); expect(screen.getByLabelText('清空已保存的访问令牌')).not.toBeChecked();
    expect(screen.getAllByRole('combobox')).toHaveLength(1); submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(update.mock.calls[0][0]).toBe('c-one'); const input = update.mock.calls[0][1];
    expect(input).toMatchObject({ kind: 'http_api', revision: 1, reportSelfMessage: true }); expect(input).not.toHaveProperty('accessToken'); expect(input).not.toHaveProperty('httpSecret');
  });
  it.each(['http_api', 'forward_ws', 'reverse_ws'] as const)('explicitly clears an existing %s token', async kind => {
    const update = vi.spyOn(api, 'updateConnection').mockResolvedValue(view({ kind, hasAccessToken: false })); const { saved } = editor(view({ kind, url: 'wss://example.test/events' }), kind);
    fireEvent.click(screen.getByLabelText('清空已保存的访问令牌')); submit();
    await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(update.mock.calls[0][1]).toMatchObject({ accessToken: '', revision: 1 });
  });
  it('rotates only a newly generated value and can explicitly clear http_post credentials', async () => {
    const user = userEvent.setup(); const update = vi.spyOn(api, 'updateConnection').mockResolvedValue(view());
    editor(view({ kind: 'http_post', url: 'https://example.test/events', hasHttpSecret: true }), 'http_post');
    await user.click(screen.getByRole('button', { name: '轮换访问令牌' })); expect((screen.getByLabelText('访问令牌') as HTMLInputElement).value).toMatch(/^[a-f0-9]{64}$/);
    expect(update).not.toHaveBeenCalled(); await user.click(screen.getByRole('button', { name: '保留原访问令牌' }));
    await user.click(screen.getByLabelText('清空已保存的访问令牌')); await user.click(screen.getByLabelText('清空已保存的HTTP 签名密钥')); submit();
    await waitFor(() => expect(update).toHaveBeenCalledOnce()); expect(update.mock.calls[0][1]).toMatchObject({ accessToken: '', httpSecret: '' });
  });
  it('retains a failed draft; revision conflict requires loading latest then explicit save', async () => {
    const user = userEvent.setup(); const latest = view({ name: '最新版本', revision: 8 });
    const update = vi.spyOn(api, 'updateConnection').mockRejectedValueOnce(new ApiError(409, 'ONEBOT_REVISION_CONFLICT')).mockResolvedValueOnce(latest);
    const list = vi.spyOn(api, 'connections').mockResolvedValue([latest]); const { saved } = editor(view());
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '我的草稿' } });
    await user.type(screen.getByLabelText('访问令牌'), 'replacement-token'); submit();
    expect(await screen.findByRole('alert')).toHaveTextContent('当前编辑已保留'); expect(screen.getByLabelText('连接名称（必填）')).toHaveValue('我的草稿');
    expect(screen.getByLabelText('访问令牌')).toHaveValue('replacement-token'); expect(list).not.toHaveBeenCalled(); expect(update).toHaveBeenCalledOnce();
    expect(screen.getByRole('button', { name: '保存修改' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: '加载最新配置' })); expect(screen.getByLabelText('连接名称（必填）')).toHaveValue('最新版本');
    expect(screen.getByLabelText('访问令牌')).toHaveValue(''); expect(update).toHaveBeenCalledOnce(); submit();
    await waitFor(() => expect(saved).toHaveBeenCalledOnce()); expect(update.mock.calls[1][1].revision).toBe(8); expect(update.mock.calls[1][1]).not.toHaveProperty('accessToken');
  });
  it('allows correcting name or port conflicts without discarding the draft', async () => {
    const update = vi.spyOn(api, 'updateConnection').mockRejectedValueOnce(new ApiError(409, 'ONEBOT_NAME_CONFLICT')).mockRejectedValueOnce(new ApiError(409, 'ONEBOT_PORT_CONFLICT'));
    editor(view()); submit(); expect(await screen.findByRole('alert')).toHaveTextContent('同一账号已有此名称');
    expect(screen.queryByRole('button', { name: '加载最新配置' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '保存修改' })).toBeEnabled(); submit();
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('端口已被')); expect(update).toHaveBeenCalledTimes(2);
  });
});

describe('managed connection list', () => {
  it.each([32, 64])('allows creating another connection with %i existing connections', async count => {
    const rows = Array.from({ length: count }, (_, index) => view({ id: `c-${index}`, name: `应用 ${index}` }));
    vi.spyOn(api, 'connections').mockResolvedValue(rows);
    const create = vi.spyOn(api, 'createConnection').mockResolvedValue(view({ id: 'new', name: '新增应用', instanceId: 'two' }));
    render(<Connections instances={instances} initialAccount="two" />);
    await screen.findByText(`${count} 个连接 · 0 个已启用`);
    const add = screen.getByRole('button', { name: '新增连接' });
    expect(add).toBeEnabled();
    expect(screen.queryByText(/连接上限/)).not.toBeInTheDocument();
    fireEvent.click(add);
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '新增应用' } });
    submit();
    await screen.findByRole('heading', { name: '新增应用' });
    expect(create).toHaveBeenCalledOnce();
    expect(screen.getByRole('button', { name: '新增连接' })).toBeEnabled();
  });
  it('supports four tabs and filters multiple connections for the same account', async () => {
    const user = userEvent.setup(); vi.spyOn(api, 'connections').mockResolvedValue([view(), view({ id: 'c-two', name: '应用二' }), view({ id: 'other', name: '另一账号', instanceId: 'two' }), view({ id: 'ws', name: 'WS入口', kind: 'forward_ws', port: 3002 })]);
    render(<Connections instances={instances} />); await screen.findByRole('heading', { name: '应用一' });
    expect(screen.getAllByRole('tab')).toHaveLength(5); await user.click(screen.getByRole('button', { name: /账号一/ }));
    expect(screen.getByRole('heading', { name: '应用二' })).toBeInTheDocument(); expect(screen.queryByRole('heading', { name: '另一账号' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: /HTTP API/ })); await user.keyboard('{ArrowRight}');
    expect(screen.getByRole('tab', { name: /正向 WS/ })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByRole('heading', { name: 'WS入口' })).toBeInTheDocument();
  });
  it('copies IPv6 addresses and separates enabled configuration from actual runtime failures', async () => {
    const user = userEvent.setup(); const original = view({ host: '::' }); vi.spyOn(api, 'connections').mockResolvedValue([original]);
    const update = vi.spyOn(api, 'updateConnection').mockResolvedValue({ ...original, enabled: true, revision: 2, status: { transport: 'http_api', instanceId: 'one', state: 'error', error: 'ONEBOT_BIND_FAILED' } });
    render(<Connections instances={instances} />); await user.click(await screen.findByRole('button', { name: '复制地址' }));
    expect(await navigator.clipboard.readText()).toBe('http://[::]:3001/'); expect(screen.getByText(/实际 IP 地址/)).toBeInTheDocument(); expect(screen.getByText(/Docker 部署/)).toBeInTheDocument();
    await user.click(screen.getByLabelText('启用 应用一')); await screen.findByText(/配置已保存，但连接运行异常/);
    const row = within(screen.getByRole('heading', { name: '应用一' }).closest('article')!);
    expect(row.getByText(/已启用/)).toBeInTheDocument(); expect(row.getByText('运行异常')).toBeInTheDocument();
    expect(update.mock.calls[0][1]).toMatchObject({ enabled: true, revision: 1 }); expect(update.mock.calls[0][1]).not.toHaveProperty('accessToken');
  });
  it('deletes only after confirmation and requires reconfirmation after a revision conflict', async () => {
    const user = userEvent.setup(); const list = vi.spyOn(api, 'connections').mockResolvedValue([view()]);
    const remove = vi.spyOn(api, 'deleteConnection').mockRejectedValueOnce(new ApiError(409, 'ONEBOT_REVISION_CONFLICT')).mockResolvedValueOnce(undefined);
    render(<Connections instances={instances} />); await user.click(await screen.findByRole('button', { name: '删除 应用一' }));
    expect(remove).not.toHaveBeenCalled(); await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '取消' })); expect(remove).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '删除 应用一' })); await user.click(screen.getByRole('button', { name: '确认删除' })); await screen.findByText(/请先读取最新版本/);
    expect(remove).toHaveBeenCalledExactlyOnceWith('c-one', 1); list.mockResolvedValue([view({ revision: 3 })]);
    await user.click(screen.getByRole('button', { name: '读取最新版本后重新确认' })); expect(remove).toHaveBeenCalledOnce();
    await user.click(screen.getByRole('button', { name: '确认删除' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(remove).toHaveBeenLastCalledWith('c-one', 3);
  });
  it('does not render legacy environment configuration', async () => {
    vi.spyOn(api, 'connections').mockResolvedValue([]);
    render(<Connections instances={instances} />);
    await screen.findByText('尚未配置 OneBot 连接');
    expect(screen.queryByText(/旧环境变量/)).not.toBeInTheDocument();
  });
});
