import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api, ApiError } from '../src/api';
import { ConnectionEditor, Connections } from '../src/Connections';
import { GLOBAL_INSTANCE_ID, connectionAddress, connectionDefaults, createConnectionInput, switchConnectionKind, validConnectionUrl, validListenHost, validateConnection } from '../src/connectionModel';
import type { ConnectionKind, ConnectionView, InstanceStatus, NodeStatus } from '../src/types';

const instance: InstanceStatus = { id: 'one', displayName: '账号一', profile: 'linux-x64-3.2.35-54395', device: { name: 'Linux', model: 'Linux', guidHex: '00', androidId: '00', qimei: '', signDeviceId: '', bound: false }, uin: 123456, nickname: '测试 QQ', state: 'stopped', connected: false, online: false, tokenReady: false, signHealthy: false, error: null, hasTickets: true };
const instances = [instance, { ...instance, id: 'two', displayName: '账号二' }];
const view = (overrides: Partial<ConnectionView> = {}): ConnectionView => ({ ...connectionDefaults('http_api', 'one'), id: 'c-one', name: '应用一', hasAccessToken: true, hasHttpSecret: false, revision: 1, status: { id: 'c-one', transport: 'http_api', instanceId: 'one', state: 'disabled' }, ...overrides });
const globalSummary = (overrides: Partial<NodeStatus> = {}): NodeStatus => ({
  id: 'global-one', connectionId: 'global-one', instanceId: GLOBAL_INSTANCE_ID, kind: 'reverse_ws', transport: 'reverse_ws',
  state: 'partial', connected: true, healthy: false, accountCount: 2, onlineCount: 2, connectedCount: 1, waitingCount: 1, errorCount: 0, connections: 2,
  accounts: [
    { id: 'global:global-one:one', connectionId: 'global-one', instanceId: 'one', accountName: '账号一', uin: '123456', kind: 'reverse_ws', transport: 'reverse_ws', state: 'connected', connected: true, online: true, healthy: true },
    { id: 'global:global-one:two', connectionId: 'global-one', instanceId: 'two', accountName: '账号二', uin: '654321', kind: 'reverse_ws', transport: 'reverse_ws', state: 'waiting_login', connected: false, online: true, healthy: false },
  ],
  ...overrides,
});
const globalView = (overrides: Partial<ConnectionView> = {}): ConnectionView => ({ ...connectionDefaults('reverse_ws', GLOBAL_INSTANCE_ID), id: 'global-one', name: '全局入口', url: 'wss://example.test/global', hasAccessToken: true, hasHttpSecret: false, revision: 4, status: globalSummary(), ...overrides });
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
    editor(view()); submit(); expect(await screen.findByRole('alert')).toHaveTextContent('同一配置范围内已有此名称');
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

describe('global reverse WS scope', () => {
  it('submits the global scope only for reverse WS and resets it on type switching', () => {
    const keep = { mode: 'keep' as const, value: '' };
    const global = { ...connectionDefaults('reverse_ws', GLOBAL_INSTANCE_ID), name: '全局入口', url: 'wss://example.test/events' };
    expect(validateConnection(global)).toBe('');
    const payload = createConnectionInput(global, keep, keep, globalView());
    expect(payload).toMatchObject({ kind: 'reverse_ws', instanceId: GLOBAL_INSTANCE_ID, name: '全局入口', revision: 4 });
    expect(payload).not.toHaveProperty('accessToken'); expect(payload).not.toHaveProperty('status'); expect(payload).not.toHaveProperty('id');
    for (const kind of ['http_api', 'forward_ws', 'http_post'] as const) expect(validateConnection({ ...global, kind })).toContain('反向 WS');
    expect(validateConnection({ ...global, instanceId: '' })).toContain('全局 · 所有账号');
    expect(switchConnectionKind(global, 'http_api', ['one', 'two']).instanceId).toBe('one');
    expect(switchConnectionKind(global, 'http_api', []).instanceId).toBe('');
    expect(switchConnectionKind(global, 'reverse_ws', ['one']).instanceId).toBe(GLOBAL_INSTANCE_ID);
    expect(switchConnectionKind({ ...connectionDefaults('http_api', 'two') }, 'reverse_ws', ['one']).instanceId).toBe('two');
  });
  it('creates a global reverse WS connection without accounts and explains the scope', async () => {
    const create = vi.spyOn(api, 'createConnection').mockResolvedValue(globalView()); const saved = vi.fn();
    render(<ConnectionEditor kind="reverse_ws" instances={[]} initialInstanceId={GLOBAL_INSTANCE_ID} onSaved={saved} onClose={vi.fn()} />);
    expect(screen.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    expect(screen.getByText(/不会自动登录账号，也不会覆盖账号单独配置的连接/)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: '全局入口' } });
    fireEvent.change(screen.getByLabelText('目标 URL（必填）'), { target: { value: 'wss://example.test/global' } });
    submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(create.mock.calls[0][0]).toMatchObject({ instanceId: GLOBAL_INSTANCE_ID, kind: 'reverse_ws', enabled: false });
    expect(create.mock.calls[0][0]).not.toHaveProperty('accessToken');
  });
  it('never keeps the global scope when switching to a per-account kind', () => {
    render(<ConnectionEditor kind="reverse_ws" instances={instances} initialInstanceId={GLOBAL_INSTANCE_ID} onSaved={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    fireEvent.change(screen.getByLabelText('连接类型'), { target: { value: 'http_api' } });
    const scope = screen.getByLabelText('所属账号（必填）');
    expect(scope).toHaveValue('one');
    expect(within(scope).queryByRole('option', { name: '全局 · 所有账号' })).not.toBeInTheDocument();
  });
  it('allows creating a global reverse WS connection from the page with zero accounts', async () => {
    vi.spyOn(api, 'connections').mockResolvedValue([]);
    const create = vi.spyOn(api, 'createConnection').mockResolvedValue(globalView());
    render(<Connections instances={[]} />);
    await screen.findByText('尚未配置 OneBot 连接');
    expect(screen.getByText(/没有账号也可以创建全局反向 WS 连接/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '新增连接' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByLabelText('连接类型')).toHaveValue('reverse_ws');
    expect(dialog.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    fireEvent.change(dialog.getByLabelText('连接名称（必填）'), { target: { value: '全局入口' } });
    fireEvent.change(dialog.getByLabelText('目标 URL（必填）'), { target: { value: 'wss://example.test/global' } });
    submit(); await waitFor(() => expect(create).toHaveBeenCalledOnce());
    expect(create.mock.calls[0][0]).toMatchObject({ instanceId: GLOBAL_INSTANCE_ID, kind: 'reverse_ws' });
  });
  it('filters global rows by scope without duplicating stored rows and counts them per account', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'connections').mockResolvedValue([globalView(), view({ id: 'c-one', name: '账号一入口' }), view({ id: 'c-two', name: '账号二入口', instanceId: 'two' })]);
    render(<Connections instances={instances} />);
    await screen.findByRole('heading', { name: '全局入口' });
    const picker = within(screen.getByRole('complementary'));
    expect(screen.getByRole('tab', { name: /全部类型/ })).toHaveTextContent('3');
    expect(within(picker.getByRole('button', { name: /账号一/ })).getByText('2')).toBeInTheDocument();
    await user.click(picker.getByRole('button', { name: /全局配置/ }));
    expect(screen.getByRole('heading', { name: '全局入口' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: '账号一入口' })).not.toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /全部类型/ })).toHaveTextContent('1');
    await user.click(picker.getByRole('button', { name: /账号一/ }));
    expect(screen.getByRole('heading', { name: '账号一入口' })).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: '账号二入口' })).not.toBeInTheDocument();
    expect(screen.getAllByRole('heading', { name: '全局入口' })).toHaveLength(1);
    expect(screen.getByRole('tab', { name: /全部类型/ })).toHaveTextContent('2');
    await user.click(picker.getByRole('button', { name: /全部账号/ }));
    expect(within(picker.getByRole('button', { name: /全部账号/ })).getByText('3')).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: '账号二入口' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /全部类型/ })).toHaveTextContent('3');
  });
  it('labels global rows, lists per-account states and prefers the selected account status', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'connections').mockResolvedValue([globalView()]);
    render(<Connections instances={instances} />);
    const row = (await screen.findByRole('heading', { name: '全局入口' })).closest('article')!;
    expect(within(row).getByText('全局 · 所有账号')).toBeInTheDocument();
    expect(within(row).getByText(/2 个账号 · 在线 2 · 已连接 1/)).toBeInTheDocument();
    expect(within(row).getByText('部分连接')).toBeInTheDocument();
    expect(within(row).getByText('账号一 · 123456')).toBeInTheDocument();
    expect(within(row).getByText('账号二 · 654321')).toBeInTheDocument();
    expect(within(row).getByText(/不会覆盖账号单独配置的连接/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /账号一/ }));
    const scoped = screen.getByRole('heading', { name: '全局入口' }).closest('article')!;
    expect(within(scoped).getByText('已连接', { selector: '.badge' })).toBeInTheDocument();
    expect(within(scoped).queryByText('部分连接')).not.toBeInTheDocument();
    expect(within(scoped).getByText('账号一 · 123456')).toBeInTheDocument();
    expect(within(scoped).queryByText('账号二 · 654321')).not.toBeInTheDocument();
  });
  it('filters runtime errors by the selected account while retaining global summary errors', async () => {
    const user = userEvent.setup();
    const summary = globalSummary();
    const failed = { ...summary.accounts![1], state: 'error', error: 'REVERSE_WS_CONNECT_FAILED' };
    vi.spyOn(api, 'connections').mockResolvedValue([globalView({ enabled: true, status: { ...summary, error: failed.error, errorCount: 1, accounts: [summary.accounts![0], failed] } })]);
    render(<Connections instances={instances} />);
    await screen.findByRole('heading', { name: '全局入口' });
    await user.selectOptions(screen.getByLabelText('连接状态'), 'error');
    const picker = within(screen.getByRole('complementary'));
    expect(screen.getByRole('heading', { name: '全局入口' })).toBeInTheDocument();
    await user.click(picker.getByRole('button', { name: /账号一/ }));
    expect(screen.queryByRole('heading', { name: '全局入口' })).not.toBeInTheDocument();
    expect(screen.getByText('没有符合条件的连接')).toBeInTheDocument();
    await user.click(picker.getByRole('button', { name: /账号二/ }));
    const row = screen.getByRole('heading', { name: '全局入口' }).closest('article')!;
    expect(within(row).getByText('运行异常', { selector: '.badge' })).toBeInTheDocument();
    expect(within(row).getByRole('alert')).toHaveTextContent('REVERSE_WS_CONNECT_FAILED');
    await user.click(picker.getByRole('button', { name: /全局配置/ }));
    expect(screen.getByRole('heading', { name: '全局入口' })).toBeInTheDocument();
    await user.click(picker.getByRole('button', { name: /全部账号/ }));
    expect(screen.getByRole('heading', { name: '全局入口' })).toBeInTheDocument();
  });
  it('renders a global connection without account statuses as waiting for accounts', async () => {
    vi.spyOn(api, 'connections').mockResolvedValue([globalView({ status: globalSummary({ state: 'waiting_login', connected: false, accountCount: 0, onlineCount: 0, connectedCount: 0, waitingCount: 0, connections: 0, accounts: [] }) })]);
    render(<Connections instances={[]} />);
    const row = (await screen.findByRole('heading', { name: '全局入口' })).closest('article')!;
    expect(within(row).getByText('等待账号上线')).toBeInTheDocument();
    expect(within(row).getByText('暂无账号连接：等待账号上线后自动建立。')).toBeInTheDocument();
    expect(within(row).queryByText(/账号不可用/)).not.toBeInTheDocument();
    expect(within(row).queryByText(/运行异常/)).not.toBeInTheDocument();
  });
  it('keeps global credentials by omission and preserves the scope through a revision conflict', async () => {
    const user = userEvent.setup();
    const latest = globalView({ revision: 9, name: '最新全局入口' });
    const update = vi.spyOn(api, 'updateConnection').mockRejectedValueOnce(new ApiError(409, 'ONEBOT_REVISION_CONFLICT')).mockResolvedValueOnce(latest);
    vi.spyOn(api, 'connections').mockResolvedValue([latest]);
    const { saved } = editor(globalView(), 'reverse_ws');
    expect(screen.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    submit();
    expect(await screen.findByRole('alert')).toHaveTextContent('当前编辑已保留');
    expect(screen.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    expect(update.mock.calls[0][1]).toMatchObject({ instanceId: GLOBAL_INSTANCE_ID, revision: 4 });
    expect(update.mock.calls[0][1]).not.toHaveProperty('accessToken');
    await user.click(screen.getByRole('button', { name: '加载最新配置' }));
    expect(screen.getByLabelText('连接名称（必填）')).toHaveValue('最新全局入口');
    expect(screen.getByLabelText('配置范围（必填）')).toHaveValue(GLOBAL_INSTANCE_ID);
    submit(); await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(update.mock.calls[1][1]).toMatchObject({ instanceId: GLOBAL_INSTANCE_ID, revision: 9 });
    expect(update.mock.calls[1][1]).not.toHaveProperty('accessToken');
  });
  it('clears a saved global credential explicitly', async () => {
    const update = vi.spyOn(api, 'updateConnection').mockResolvedValue(globalView({ hasAccessToken: false }));
    const { saved } = editor(globalView(), 'reverse_ws');
    fireEvent.click(screen.getByLabelText('清空已保存的访问令牌')); submit();
    await waitFor(() => expect(saved).toHaveBeenCalledOnce());
    expect(update.mock.calls[0][1]).toMatchObject({ accessToken: '', instanceId: GLOBAL_INSTANCE_ID, revision: 4 });
  });
  it('explains the impact of deleting a global connection on all accounts', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'connections').mockResolvedValue([globalView()]);
    const remove = vi.spyOn(api, 'deleteConnection').mockResolvedValue(undefined);
    render(<Connections instances={instances} />);
    await user.click(await screen.findByRole('button', { name: '删除 全局入口' }));
    const dialog = within(screen.getByRole('dialog'));
    expect(dialog.getByText(/全局配置：影响所有账号（当前 2 个）及将来新增的账号/)).toBeInTheDocument();
    await user.click(dialog.getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(remove).toHaveBeenCalledExactlyOnceWith('global-one', 4));
  });
});
