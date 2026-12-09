import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { api, ApiError, setCsrf } from '../src/api';
import { DefaultNodesEditor, DefaultNodesPanel } from '../src/DefaultNodes';
import { connectionDefaults } from '../src/connectionModel';
import type { ConnectionKind, ConnectionView, DefaultConnections, DefaultConnectionsInput } from '../src/types';

const node = (kind: ConnectionKind, name = kind): ConnectionView => ({ ...connectionDefaults(kind, 'defaults'), id: crypto.randomUUID(), name, url: kind === 'reverse_ws' ? 'wss://example.test/events' : 'https://example.test/events', hasAccessToken: true, hasHttpSecret: kind === 'http_post', revision: 1, status: null });
const initial: DefaultConnections = { revision: 3, connections: [node('http_api'), node('http_post'), node('forward_ws'), node('reverse_ws')] };
const confirmed = (input: DefaultConnectionsInput): DefaultConnections => ({ revision: input.revision + 1, connections: input.connections.map(item => {
  const { accessToken, httpSecret, ...fields } = item;
  return { ...fields, revision: 1, status: null, hasAccessToken: accessToken === undefined ? true : !!accessToken, hasHttpSecret: !!httpSecret };
}) });

describe('default OneBot nodes', () => {
  it('loads all four groups and retries a failed read', async () => {
    const user = userEvent.setup();
    const read = vi.spyOn(api, 'defaultConnections').mockRejectedValueOnce(new Error('读取失败')).mockResolvedValue(initial);
    render(<DefaultNodesPanel />);
    expect(await screen.findByRole('alert')).toHaveTextContent('读取失败');
    await user.click(screen.getByRole('button', { name: '重试' }));
    for (const name of ['HTTP API', 'HTTP 上报', '正向 WS', '反向 WS']) expect(await screen.findByRole('region', { name })).toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(2);
  });

  it('edits, toggles, removes and undoes locally before saving the whole template', async () => {
    const user = userEvent.setup(); const save = vi.fn().mockImplementation(confirmed);
    const create = vi.spyOn(api, 'createConnection'); const update = vi.spyOn(api, 'updateConnection');
    render(<DefaultNodesEditor initial={initial} onSave={save} />);
    await user.click(screen.getByRole('checkbox', { name: '启用 http_api' }));
    await user.click(screen.getByRole('button', { name: '删除 http_post' }));
    await user.click(screen.getByRole('button', { name: '移除节点' }));
    expect(screen.queryByRole('article', { name: 'http_post' })).not.toBeInTheDocument();
    expect(save).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '撤销未保存修改' }));
    expect(screen.getByRole('checkbox', { name: '启用 http_api' })).not.toBeChecked();
    expect(screen.getByRole('article', { name: 'http_post' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '编辑 reverse_ws' }));
    fireEvent.change(screen.getByLabelText('目标 URL（必填）'), { target: { value: 'wss://changed.test/bot' } });
    expect(screen.queryByLabelText('配置范围（必填）')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '确认修改' }));
    expect(save).not.toHaveBeenCalled(); expect(update).not.toHaveBeenCalled(); expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: '保存默认节点' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    const payload = save.mock.calls[0][0] as DefaultConnectionsInput;
    expect(payload.revision).toBe(3); expect(payload.connections).toHaveLength(4);
    expect(payload.connections[3]).toMatchObject({ url: 'wss://changed.test/bot', instanceId: 'defaults' });
    expect(payload.connections[3]).not.toHaveProperty('accessToken');
    for (const item of payload.connections) { expect(item).not.toHaveProperty('status'); expect(item).not.toHaveProperty('hasAccessToken'); }
    expect(await screen.findByText(/默认节点已保存/)).toBeInTheDocument();
    expect(screen.queryByText('有未保存修改')).not.toBeInTheDocument();
  });

  it.each(['HTTP API', 'HTTP 上报', '正向 WS', '反向 WS'])('adds multiple %s nodes without an account and validates names', async title => {
    const user = userEvent.setup(); const save = vi.fn().mockImplementation(confirmed);
    render(<DefaultNodesEditor initial={{ revision: 0, connections: [] }} onSave={save} />);
    expect(screen.getByText('新账号将不创建任何默认节点。')).toBeInTheDocument();
    for (let index = 1; index <= 2; index++) {
      await user.click(screen.getByRole('button', { name: `添加${title}` }));
      expect(screen.getByLabelText('连接名称（必填）')).toHaveValue(`${title} ${index}`);
      const url = screen.queryByLabelText('目标 URL（必填）');
      if (url) fireEvent.change(url, { target: { value: title === '反向 WS' ? 'wss://example.test/ws' : 'https://example.test/events' } });
      await user.click(screen.getByRole('button', { name: '添加到模板' }));
    }
    expect(within(screen.getByRole('region', { name: title })).getAllByRole('article')).toHaveLength(2);
    expect(save).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: `编辑 ${title} 2` }));
    fireEvent.change(screen.getByLabelText('连接名称（必填）'), { target: { value: `${title} 1` } });
    await user.click(screen.getByRole('button', { name: '确认修改' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('不可重复');
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '取消' }));
    await user.click(screen.getByRole('button', { name: '保存默认节点' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    const entries = save.mock.calls[0][0].connections;
    expect(entries).toHaveLength(2); expect(entries[0].id).not.toBe(entries[1].id);
    expect(entries.every((item: ConnectionView) => item.instanceId === 'defaults' && !item.enabled)).toBe(true);
  });

  it('retains draft tokens between edits and drops them on undo or successful save', async () => {
    const user = userEvent.setup(); const save = vi.fn().mockImplementation(confirmed);
    render(<DefaultNodesEditor initial={initial} onSave={save} />);
    await user.click(screen.getByRole('button', { name: '编辑 reverse_ws' }));
    fireEvent.change(screen.getByLabelText('访问令牌'), { target: { value: 'draft-token' } });
    await user.click(screen.getByRole('button', { name: '确认修改' }));
    await user.click(screen.getByRole('button', { name: '编辑 reverse_ws' }));
    expect(screen.getByLabelText('访问令牌')).toHaveValue('draft-token');
    await user.click(screen.getByRole('button', { name: '保留原访问令牌' }));
    await user.click(screen.getByRole('button', { name: '确认修改' }));
    await user.click(screen.getByRole('button', { name: '编辑 http_post' }));
    await user.click(screen.getByLabelText('清空已保存的访问令牌'));
    await user.click(screen.getByLabelText('清空已保存的HTTP 签名密钥'));
    await user.click(screen.getByRole('button', { name: '确认修改' }));
    await user.click(screen.getByRole('button', { name: '保存默认节点' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    const input = save.mock.calls[0][0];
    expect(input.connections[1]).toMatchObject({ accessToken: '', httpSecret: '' });
    expect(input.connections[3]).not.toHaveProperty('accessToken');
    await user.click(screen.getByRole('button', { name: '编辑 reverse_ws' }));
    expect(screen.getByLabelText('访问令牌')).toHaveValue('');
  });

  it('keeps a conflicting draft until explicitly reloading and can save an empty template', async () => {
    const user = userEvent.setup();
    const save = vi.fn().mockRejectedValueOnce(new ApiError(409, 'ONEBOT_REVISION_CONFLICT'));
    const read = vi.spyOn(api, 'defaultConnections').mockResolvedValue({ revision: 8, connections: [] });
    render(<DefaultNodesEditor initial={initial} onSave={save} />);
    await user.click(screen.getByRole('checkbox', { name: '启用 reverse_ws' }));
    await user.click(screen.getByRole('button', { name: '保存默认节点' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('当前草稿已保留');
    expect(screen.getByRole('checkbox', { name: '启用 reverse_ws' })).toBeChecked();
    expect(screen.getByRole('button', { name: '保存默认节点' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: '重新读取' }));
    await waitFor(() => expect(read).toHaveBeenCalledOnce());
    expect(await screen.findByText('新账号将不创建任何默认节点。')).toBeInTheDocument();
    save.mockImplementation(confirmed);
    await user.click(screen.getByRole('button', { name: '保存默认节点' }));
    await waitFor(() => expect(save).toHaveBeenLastCalledWith({ revision: 8, connections: [] }));
  });

  it('uses the authenticated defaults API contract', async () => {
    const fetcher = vi.fn().mockImplementation(async () => new Response(JSON.stringify(initial), { headers: { 'Content-Type': 'application/json' } }));
    vi.stubGlobal('fetch', fetcher); setCsrf('test-csrf');
    try {
      expect(await api.defaultConnections()).toEqual(initial);
      await api.saveDefaultConnections({ revision: 3, connections: [] });
      expect(fetcher.mock.calls[0][0]).toBe('/admin/api/onebot/defaults');
      const [path, options] = fetcher.mock.calls[1];
      expect(path).toBe('/admin/api/onebot/defaults'); expect(options.method).toBe('PUT');
      expect(options.headers.get('X-CSRF-Token')).toBe('test-csrf'); expect(options.credentials).toBe('same-origin');
      expect(JSON.parse(options.body)).toEqual({ revision: 3, connections: [] });
    } finally { setCsrf(); }
  });
});
