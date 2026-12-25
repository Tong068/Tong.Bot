import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import { filterLogs, Logs, type LiveData } from '../src/LogViewer';
import { createLogSearch } from '../src/logFilter';
import { CopyButton } from '../src/ui';
import { LiveStore } from '../src/stream';
import { api } from '../src/api';
import type { QqLog } from '../src/types';

const base: QqLog = { eventId: '1', time: '2026-12-07T02:00:00Z', instanceId: 'one', account: 123, accountName: '主账号', direction: 'system', kind: 'lifecycle', chatType: '', chatId: 0, chatName: '', senderId: 0, senderName: '', summary: '账号已上线', level: 'INFO', category: 'account' };
const rows: QqLog[] = [base, { ...base, eventId: '2', kind: 'message', direction: 'out', category: 'message', level: 'WARN', summary: '消息发送结果未知', requestId: 'message-one', parentRequestId: 'http-one', code: 'REQUEST_TIMEOUT' }, { ...base, eventId: '3', instanceId: 'two', category: 'signing', level: 'ERROR', summary: '签名服务失败' }];

it('combines severity, category, presets and parent request searches', () => {
  expect(filterLogs(rows, 'one', '', '', '', '', '', 'errors')).toEqual([rows[1]]);
  expect(filterLogs(rows, '', '', '', 'http-one')).toEqual([rows[1]]);
  expect(filterLogs(rows, '', '', '', '主账号', 'ERROR', 'signing')).toEqual([rows[2]]);
  expect(filterLogs(rows, '', '', '', '', '', '', 'messages')).toEqual([rows[1]]);
});

it('switches activity presets with native controls and resets all filters', async () => {
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} });
  const user = userEvent.setup();
  const live: LiveData = { epoch: 0, logs: rows, events: [], status: 'live', gap: '', error: '', droppedEvents: 0, droppedLogs: 0, serverDropped: 0, reloadLogs: vi.fn() };
  render(<Logs live={live} instances={[]} />);
  await user.click(screen.getByRole('radio', { name: '异常' }));
  expect(screen.getByText('2 / 3 条')).toBeInTheDocument();
  await user.selectOptions(screen.getByLabelText('等级'), 'ERROR');
  expect(screen.getByText('1 / 3 条')).toBeInTheDocument();
  await user.click(screen.getByRole('button', { name: '重置筛选' }));
  expect(screen.getByRole('radio', { name: '全部活动' })).toBeChecked();
  expect(screen.getByText('3 / 3 条')).toBeInTheDocument();
});

it('merges projected account events and snapshots without duplicating logs or losing account invalidation', async () => {
  const store = new LiveStore(); const changed = vi.fn(); store.subscribeAccounts(changed);
  store.accept({ sequence: 1, kind: 'account', time: base.time, instanceId: 'one', data: { state: 'online-verified' }, log: base });
  store.accept({ sequence: 2, kind: 'message-send', time: base.time, instanceId: 'one', data: {}, log: rows[1] });
  store.flush();
  expect(changed).toHaveBeenCalledOnce();
  expect(store.snapshot().logs).toEqual(rows.slice(0, 2));
  vi.spyOn(api, 'logs').mockResolvedValue(rows.slice(0, 2)); await store.reloadLogs();
  expect(store.snapshot().logs).toHaveLength(2); expect(store.snapshot().events[0].kind).toBe('account');
  store.stop();
});

it('空筛选复用原数组，结构化筛选不读取正文', () => {
  const read = vi.fn(() => '正文');
  const logs = [{ ...base, get content() { return read(); } }];
  expect(filterLogs(logs, '', '', '', '')).toBe(logs);
  expect(filterLogs(logs, 'one', '', '', '')).toHaveLength(1);
  expect(read).not.toHaveBeenCalled();
});

it('同一搜索只检查新对象，缓存未命中并区分 ID 相同的替换记录', () => {
  const read = vi.fn(() => '正文');
  const first = { ...base, get content() { return read(); } };
  const matches = createLogSearch('Timeout')!;
  expect(matches(first)).toBe(false);
  expect(matches(first)).toBe(false);
  expect(read).toHaveBeenCalledOnce();
  expect(matches({ ...base, content: 'TIMEOUT' })).toBe(true);
  expect(createLogSearch('正文')!(first)).toBe(true);
  expect(read).toHaveBeenCalledTimes(2);
});

it('只在点击复制时序列化日志', async () => {
  const user = userEvent.setup();
  const text = vi.fn(() => JSON.stringify(base, null, 2));
  render(<CopyButton text={text} />);
  expect(text).not.toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: '复制' }));
  expect(text).toHaveBeenCalledOnce();
  expect(await navigator.clipboard.readText()).toBe(JSON.stringify(base, null, 2));
});
