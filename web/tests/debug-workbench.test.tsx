import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { File as NodeFile } from 'node:buffer';
import { api } from '../src/api';
import { Debug } from '../src/Debug';
import { buildActionParams } from '../src/tong/lib/action-params';
import { fromOneBot, newSeg, toOneBot, messageBuilderSegmentKinds, validateSegs } from '../src/tong/components/debug/message-builder';
import { createDebugClient, readFrames } from '../src/tong/lib/api';
import { ParamField } from '../src/tong/components/debug/param-field';
import { DeliveryNotice } from '../src/tong/components/debug/delivery-notice';
import { LiveActivity } from '../src/tong/components/debug/live-activity';
import { Picker } from '../src/tong/components/ui/picker';
import type { DebugStreamMessage } from '../src/tong/types';
import type { ActionDescriptor, InstanceStatus } from '../src/types';

const mock = vi.hoisted(() => ({ invoke: vi.fn(), upload: vi.fn(), invokeStream: vi.fn(), stream: vi.fn() }));
const client = vi.hoisted(() => ({ debug: mock }));
vi.mock('../src/tong/lib/api', async original => ({ ...await original<typeof import('../src/tong/lib/api')>(), useApi: () => client }));
const instance = { id: 'one', displayName: '测试账号', uin: 123456, online: true } as InstanceStatus;
const descriptor: ActionDescriptor = {
  action: 'send_private_msg', description: '发送私聊消息', readOnly: false, category: '消息',
  parameters: { user_id: { type: 'int64', required: true, description: '接收方 QQ 号' }, message: { type: 'message', required: true, description: '文本或消息段数组' } },
  example: { params: { user_id: 123456, message: 'hello' } }, returns: { type: 'object', properties: { message_id: { type: 'integer' } } },
  coverage: '部分支持', reason: 'TEMP_SESSION_FILES_REQUIRE_FRIEND_ROUTE', aliases: ['private_fixture'], returnsDescription: '返回消息 ID',
};
beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
  mock.invoke.mockReset().mockResolvedValue({ status: 'ok', retcode: 0, data: [] });
  mock.upload.mockReset().mockResolvedValue({ status: 'ok', path: 'upload://fixture', size: 5 });
  mock.stream.mockReset().mockImplementation((_onMessage, onStatus) => { onStatus('open'); return vi.fn(); });
  localStorage.clear(); vi.spyOn(api, 'catalog').mockResolvedValue([descriptor]);
});
async function choose(user: ReturnType<typeof userEvent.setup>, action = descriptor.action) {
  await user.click(screen.getByRole('tab', { name: /API 浏览器/ }));
  await user.click(await screen.findByRole('button', { name: new RegExp(action) }));
  await user.click(screen.getByRole('button', { name: '试一下' }));
}
describe('Tong workbench', () => {
  it('buffers hidden activity without mounting rows, batches visible updates and discards stale callbacks after pause', async () => {
    let incoming!: (message: DebugStreamMessage) => void; const stop = vi.fn();
    mock.stream.mockImplementation((next, status) => { incoming = next; status('open'); return stop; });
    const message = (action: string): DebugStreamMessage => ({ kind: 'action', uin: '123456', action, params: {}, response: { status: 'ok' }, ms: 1 });
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');
    const view = render(<LiveActivity active={false} />);
    try {
      act(() => incoming(message('hidden_action')));
      await act(() => new Promise(resolve => setTimeout(resolve, 150)));
      expect(view.container).toBeEmptyDOMElement();
      view.rerender(<LiveActivity active />);
      expect(screen.getByRole('button', { name: /hidden_action/ })).toBeInTheDocument();
      act(() => { incoming(message('batch_one')); incoming(message('batch_two')); });
      expect(screen.queryByRole('button', { name: /batch_one/ })).not.toBeInTheDocument();
      await act(() => new Promise(resolve => setTimeout(resolve, 150)));
      expect(screen.getByRole('button', { name: /batch_two/ })).toBeInTheDocument();
      visibility.mockReturnValue('hidden');
      act(() => document.dispatchEvent(new Event('visibilitychange')));
      act(() => incoming(message('background_action')));
      await act(() => new Promise(resolve => setTimeout(resolve, 150)));
      expect(screen.queryByRole('button', { name: /background_action/ })).not.toBeInTheDocument();
      visibility.mockReturnValue('visible');
      act(() => document.dispatchEvent(new Event('visibilitychange')));
      expect(screen.getByRole('button', { name: /background_action/ })).toBeInTheDocument();
      act(() => incoming(message('pending_clear')));
      fireEvent.click(screen.getByRole('button', { name: '清空' }));
      await act(() => new Promise(resolve => setTimeout(resolve, 150)));
      expect(screen.queryByRole('button', { name: /pending_clear/ })).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: '暂停' }));
      act(() => incoming(message('stale_action')));
      await act(() => new Promise(resolve => setTimeout(resolve, 150)));
      expect(screen.queryByRole('button', { name: /stale_action/ })).not.toBeInTheDocument();
      expect(stop).toHaveBeenCalledOnce();
    } finally { view.unmount(); }
  });

  it('loads composer contacts only on first visit and preserves its draft on subsequent visits', async () => {
    const user = userEvent.setup(); render(<Debug instances={[instance]} />);
    await screen.findByRole('button', { name: '选择 action' });
    expect(mock.invoke).not.toHaveBeenCalled();
    await user.click(screen.getByRole('tab', { name: '消息构建' }));
    await waitFor(() => expect(mock.invoke).toHaveBeenCalledWith('one', 'get_group_list', expect.anything()));
    await user.click(screen.getByRole('button', { name: '添加段' }));
    await user.click(screen.getByRole('button', { name: '文本' }));
    await user.type(screen.getByPlaceholderText('文本内容'), '保留草稿');
    await user.click(screen.getByRole('tab', { name: '测试台' }));
    await user.click(screen.getByRole('tab', { name: '消息构建' }));
    expect(screen.getByPlaceholderText('文本内容')).toHaveValue('保留草稿');
  });

  it('reopens a picker on the first deliberate click after selecting an option', async () => {
    const user = userEvent.setup(); const onChange = vi.fn();
    render(<Picker ariaLabel="选择项目" value="" onChange={onChange} options={[{ value: 'item', label: '条目' }]} />);
    await user.click(screen.getByRole('button', { name: '选择项目' }));
    await user.click(screen.getByRole('option', { name: '条目' }));
    expect(onChange).toHaveBeenCalledWith('item');
    await user.click(screen.getByRole('button', { name: '选择项目' }));
    expect(screen.getByPlaceholderText('搜索名称 / 号码…')).toBeVisible();
  });
  it('shows documentation, form fields and examples without invoking, and preserves drafts across tabs', async () => {
    const user = userEvent.setup(); render(<Debug instances={[instance]} />);
    await choose(user);
    expect(screen.getByRole('tab', { name: '测试台' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('接收方 QQ 号')).toBeVisible(); expect(screen.getByText('文本或消息段数组')).toBeVisible();
    expect(mock.invoke.mock.calls.some(([, action]) => action === descriptor.action)).toBe(false);
    await user.click(screen.getByRole('button', { name: '填入示例' }));
    expect(screen.getByLabelText('参数 JSON')).toHaveValue(JSON.stringify(descriptor.example.params, null, 2));
    fireEvent.change(screen.getByLabelText('参数 JSON'), { target: { value: '{"user_id":"9007199254740993","message":"hello"}' } });
    await user.click(screen.getByRole('tab', { name: '消息构建' })); await user.click(screen.getByRole('tab', { name: '测试台' }));
    expect(screen.getByLabelText('参数 JSON')).toHaveValue('{"user_id":"9007199254740993","message":"hello"}');
    await user.click(screen.getByRole('button', { name: '执行' }));
    await waitFor(() => expect(mock.invoke).toHaveBeenCalledWith('one', 'send_private_msg', { user_id: '9007199254740993', message: 'hello' }));
    await user.click(screen.getByRole('button', { name: /历史/ })); expect(screen.getByText('调用历史')).toBeVisible();
    await user.click(screen.getByRole('button', { name: /send_private_msg/ }));
    expect(screen.getByLabelText('参数 JSON')).toHaveValue(JSON.stringify({ user_id: '9007199254740993', message: 'hello' }, null, 2));
  });
  it('requires confirmation for destructive actions and never retries unknown delivery', async () => {
    const user = userEvent.setup(); vi.mocked(api.catalog).mockResolvedValue([{ ...descriptor, action: 'delete_msg', parameters: {}, example: { params: {} } }]);
    mock.invoke.mockResolvedValue({ status: 'failed', retcode: 100, delivery: 'unknown' });
    render(<Debug instances={[instance]} />); await choose(user, 'delete_msg');
    await user.click(screen.getByRole('button', { name: '执行' }));
    expect(mock.invoke.mock.calls.some(([, action]) => action === 'delete_msg')).toBe(false);
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '确认执行' }));
    expect(await screen.findByText(/执行结果未知/)).toBeVisible();
    expect(mock.invoke.mock.calls.filter(([, action]) => action === 'delete_msg')).toHaveLength(1);
  });
  it('keeps the upstream message segment choices, supports ordering and never sends on edit', async () => {
    const user = userEvent.setup(); render(<Debug instances={[instance]} />);
    await user.click(screen.getByRole('tab', { name: '消息构建' }));
    await user.click(screen.getByRole('button', { name: '添加段' }));
    await user.click(screen.getByRole('button', { name: '文本' }));
    await user.type(screen.getByPlaceholderText('文本内容'), '你好');
    await user.click(screen.getByRole('button', { name: '添加段' }));
    await user.click(screen.getByRole('button', { name: '图片' }));
    await user.click(screen.getByRole('button', { name: '上传' }));
    const file = document.querySelector<HTMLInputElement>('input[type=file]')!;
    await user.upload(file, new File(['image'], 'example.png', { type: 'image/png' }));
    await waitFor(() => expect(mock.upload).toHaveBeenCalledWith('one', expect.any(File), expect.objectContaining({ signal: expect.any(AbortSignal) })));
    expect(mock.invoke.mock.calls.some(([, action]) => action.startsWith('send_'))).toBe(false);
    expect(screen.getByText('你好', { exact: true })).toBeVisible();
  });
  it('uses real event/action payloads, pauses subscriptions, clears locally and preserves filters', async () => {
    const user = userEvent.setup(); const stop = vi.fn(); let incoming!: (message: DebugStreamMessage) => void;
    mock.stream.mockImplementation((next, status) => { incoming = next; status('open'); return stop; });
    render(<Debug instances={[instance]} />);
    await act(async () => incoming({ kind: 'event', uin: '123456', event: { post_type: 'message', message_type: 'group', raw_message: '测试事件' } }));
    await user.click(screen.getByRole('tab', { name: '实时活动' }));
    await user.click(screen.getByRole('button', { name: /message.group/ })); expect(screen.getByText(/测试事件/)).toBeVisible();
    await act(async () => incoming({ kind: 'action', uin: '123456', action: 'get_status', params: {}, response: { status: 'ok' }, ms: 18 }));
    await user.click(screen.getByRole('radio', { name: '调用' }));
    expect(screen.queryByRole('button', { name: /message.group/ })).not.toBeInTheDocument(); expect(await screen.findByRole('button', { name: /get_status/ })).toBeVisible();
    await user.click(screen.getByRole('button', { name: '暂停' })); expect(stop).toHaveBeenCalledOnce();
    await user.click(screen.getByRole('button', { name: '清空' })); expect(screen.queryByRole('button', { name: /get_status/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '继续' })); expect(mock.stream).toHaveBeenCalledTimes(2);
  });
  it('preserves large IDs and constrains recursive forward messages', () => {
    expect(buildActionParams([{ name: 'id', type: 'int64', required: true }], { id: '9007199254740993' })).toEqual({ id: '9007199254740993' });
    expect(() => buildActionParams([{ name: 'id', type: 'int64', required: true }], {})).toThrow('必填');
    expect(buildActionParams([{ name: 'enabled', type: 'bool', required: false, default: true }], {})).toEqual({ enabled: true });
    const reply = { ...newSeg('reply'), k: 'reply' as const, id: '9007199254740993' };
    expect(toOneBot([reply])[0].data.id).toBe('9007199254740993');
    expect(messageBuilderSegmentKinds('message', [])).not.toContain('node');
    expect(messageBuilderSegmentKinds('forward', [])).toEqual(['node']);
    expect(validateSegs([newSeg('image')])).not.toBeNull();
  });
  it('decodes split stream frames and rejects an incomplete response', async () => {
    const onFrame = vi.fn(); const encoder = new TextEncoder();
    const response = new Response(new ReadableStream({ start(controller) {
      controller.enqueue(encoder.encode('{"status":"ok","data":{"type":"stream"}}\n{"status":'));
      controller.enqueue(encoder.encode('"ok","data":{"type":"response"}}\n')); controller.close();
    } }));
    await readFrames(response, onFrame); expect(onFrame).toHaveBeenCalledTimes(2);
    await expect(readFrames(new Response('{"status":"ok","data":{"type":"stream"}}\n'), vi.fn())).rejects.toThrow('提前断开');
  });
  it('restores message segments from JSON and retains unsupported fields in raw mode', async () => {
    const user = userEvent.setup();
    const value = '[{"type":"text","data":{"text":"保留文字"}},{"type":"reply","data":{"id":"9007199254740993"}}]';
    expect(toOneBot(fromOneBot(value)!)).toEqual(JSON.parse(value));
    const onChange = vi.fn();
    const props = { param: { name: 'message', type: 'message', required: true }, onChange, uin: 'one', groupContext: '', actionName: 'send_group_msg' };
    const view = render(<ParamField {...props} value={value} />);
    expect(screen.getByPlaceholderText('文本内容')).toHaveValue('保留文字');
    const extra = '[{"type":"image","data":{"file":"upload://a","summary":"图片说明"}}]';
    view.rerender(<ParamField {...props} value={extra} />);
    expect(screen.getByLabelText('消息原文')).toHaveValue(extra);
    await user.click(screen.getByRole('radio', { name: '构建器' }));
    expect(screen.getByLabelText('消息原文')).toHaveValue(extra);
    expect(onChange).not.toHaveBeenCalled();
  });
  it('clears the message target when changing accounts', async () => {
    const user = userEvent.setup();
    mock.invoke.mockResolvedValue({ status: 'ok', data: [{ group_id: '987654', group_name: '原账号的群' }] });
    render(<Debug instances={[{ ...instance, id: 'switch-one' }, { ...instance, id: 'switch-two', displayName: '另一个账号' }]} />);
    await user.click(screen.getByRole('tab', { name: '消息构建' }));
    await user.click(screen.getByRole('button', { name: '选择群' }));
    await user.click(await screen.findByRole('option', { name: /原账号的群/ }));
    await user.click(screen.getByRole('button', { name: /^账号:/ }));
    await user.click(screen.getByRole('option', { name: /另一个账号/ }));
    expect(screen.getByRole('button', { name: '选择群' })).toHaveTextContent('选择群…');
  });
  it('uploads account-scoped chunks and finalizes once before returning a usable path', async () => {
    const requests: Array<{ instanceId: string; action: string; params: Record<string, unknown> }> = [];
    vi.stubGlobal('fetch', vi.fn(async (_url, init) => {
      const body = JSON.parse(init.body); requests.push(body);
      return Response.json({ status: 'ok', data: body.params.is_complete ? { file_path: 'upload://complete' } : { type: 'stream' } });
    }));
    const file = new NodeFile([new Uint8Array(262145)], 'test.bin') as unknown as File;
    const progress = vi.fn(); const adapter = createDebugClient(() => [instance]);
    expect(await adapter.debug.upload('one', file, { onProgress: progress })).toMatchObject({ path: 'upload://complete' });
    expect(requests).toHaveLength(3);
    expect(requests.every(r => r.instanceId === 'one' && r.action === 'upload_file_stream')).toBe(true);
    expect(requests.map(r => r.params.chunk_index)).toEqual([0, 1, undefined]);
    expect(new Set(requests.map(r => r.params.stream_id)).size).toBe(1);
    expect(requests.at(-1)?.params.is_complete).toBe(true);
    expect(progress).toHaveBeenLastCalledWith(1);
  });
  it('does not retry failed uploads, finalize incomplete files, or upload after cancellation', async () => {
    const fetch = vi.fn(async () => Response.json({ status: 'failed', message: '分片拒绝' })); vi.stubGlobal('fetch', fetch);
    const file = new NodeFile(['fixture'], 'test.bin') as unknown as File;
    const adapter = createDebugClient(() => [instance]);
    await expect(adapter.debug.upload('one', file)).rejects.toThrow('分片拒绝');
    expect(fetch).toHaveBeenCalledTimes(1);
    await expect(adapter.debug.upload('one', file, { signal: AbortSignal.abort() })).rejects.toThrow();
    await expect(adapter.debug.upload('deleted', file)).rejects.toThrow('账号已不存在');
    expect(fetch).toHaveBeenCalledTimes(1);
  });
  it.each([
    { delivery: 'unknown' }, { previous_delivery: 'unknown' }, { upload_delivery: 'unknown' },
  ])('retains unknown delivery feedback for %j', value => {
    render(<DeliveryNotice value={{ status: 'failed', ...value }} />);
    expect(screen.getByText(/执行结果未知/)).toBeVisible();
  });
  it.each([
    { batch_delivery: 'partially-accepted' }, { upload_batch_delivery: 'partially-accepted' }, { delivery: 'server-accepted' },
  ])('retains accepted delivery feedback for %j', value => {
    render(<DeliveryNotice value={{ status: 'failed', ...value }} />);
    expect(screen.getByText(/已有阶段被服务器接受/)).toBeVisible();
  });
});
